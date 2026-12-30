use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const TOKEN: &str = "local-test-usage-secret";
const KEY_A: &str = "fixture-api-key-account-a";
const KEY_B: &str = "fixture-api-key-account-b";
const SCRIPT: &str =
    r#"({request: {method: 'GET', url: '/quota'}, extractor: () => ({remaining: 0, unit: '%'})})"#;

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "jbots-usage-{}-{time}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn models_and_groups(entries: &[(&[&str], &str, Option<&str>)]) -> (Value, Value) {
    let models: Vec<_> = entries
        .iter()
        .flat_map(|&(ids, key, instance)| {
            ids.iter().map(move |id| json!({
        "id": id, "base_url": "https://relay.example/v1", "api_key": key, "provider": "openai",
        "metadata": {"provider_instance_id": instance},
    }))
        })
        .collect();
    let providers: Vec<_> = entries.iter().map(|&(ids, _, _)| json!({
        "sourceId": ids[0], "modelIds": ids, "name": "Same label", "enabledCount": ids.len(),
    })).collect();
    (
        json!(models),
        json!({"models": models, "providers": providers}),
    )
}

fn draft(enabled: bool) -> Value {
    json!({"enabled": enabled, "template": "custom", "code": SCRIPT, "interval": 0,
        "timeout": 10, "display": "auto", "userId": "test-user"})
}

async fn execute(
    root: &Path,
    models: &Value,
    groups: &Value,
    request: Value,
    remote: bool,
) -> Result<Value, String> {
    super::execute(
        root,
        || std::future::ready(Ok((models.clone(), groups.clone()))),
        request,
        remote,
    )
    .await
}

fn offline(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(test);
}

#[test]
fn legacy_group_survives_first_model_deletion_and_keeps_same_name_accounts_separate() {
    offline(async {
        let root = Scratch::new();
        let (models, groups) =
            models_and_groups(&[(&["a", "b"], KEY_A, None), (&["c"], KEY_B, None)]);
        let initial = execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"get","sourceId":"a"}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(initial["config"]["enabled"], false);
        assert_eq!(initial["config"]["timeout"], 10);
        assert_eq!(initial["config"]["interval"], 5);
        assert_eq!(initial["config"]["template"], initial["templates"][0]["id"]);
        let mut config = draft(true);
        config["accessToken"] = json!(TOKEN);
        let saved = execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"save","sourceId":"a","config":config}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(saved["config"]["hasToken"], true);
        assert!(saved["config"].get("accessToken").is_none());
        assert!(!saved.to_string().contains(TOKEN));
        for name in ["usage.key", "usage.vault"] {
            let path = root.0.join(name);
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes
                .windows(TOKEN.len())
                .any(|window| window == TOKEN.as_bytes()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        let (models, groups) = models_and_groups(&[(&["b"], KEY_A, None), (&["c"], KEY_B, None)]);
        let rows = execute(&root.0, &models, &groups, json!({"action":"list"}), true)
            .await
            .unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["sourceId"], "b");
        assert_eq!(rows[0]["modelIds"], json!(["b"]));
        assert_eq!(rows[0]["items"], json!([]));
        assert_eq!(rows[0]["state"], "pending");
        assert_eq!(rows[0]["interval"], 0);
        let editor = execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"get","sourceId":"b"}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(editor["config"]["hasToken"], true);
    });
}

#[test]
fn authorization_is_revoked_on_connection_change_even_if_the_change_is_undone() {
    offline(async {
        let root = Scratch::new();
        let (models, groups) = models_and_groups(&[(&["a", "b"], KEY_A, Some("provider"))]);
        let mut config = draft(true);
        config["accessToken"] = json!(TOKEN);
        execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"save","sourceId":"b","config":config}),
            false,
        )
        .await
        .unwrap();
        let (edited_models, edited_groups) =
            models_and_groups(&[(&["b"], KEY_B, Some("provider"))]);
        let rows = execute(
            &root.0,
            &edited_models,
            &edited_groups,
            json!({"action":"list"}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(rows[0]["state"], "auth");
        assert_eq!(rows[0]["items"], json!([]));
        assert_eq!(
            execute(
                &root.0,
                &edited_models,
                &edited_groups,
                json!({"action":"refresh"}),
                true
            )
            .await
            .unwrap(),
            json!([])
        );
        let editor = execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"get","sourceId":"a"}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(editor["config"]["hasToken"], false);
        assert!(editor["config"].get("allowRemote").is_none());
        assert_eq!(editor["config"]["code"], SCRIPT);
        let saved = execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"save","sourceId":"a","config":draft(false)}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(saved["config"]["code"], SCRIPT);
        assert_eq!(
            execute(&root.0, &models, &groups, json!({"action":"list"}), false)
                .await
                .unwrap(),
            json!([])
        );
    });
}

#[test]
fn legacy_disk_sharing_survives_save_but_never_controls_new_authorization() {
    offline(async {
        const ENTRY: &str = "usage-settings-v1";
        let (models, groups) = models_and_groups(&[(&["a"], KEY_A, None)]);
        for legacy in [false, true] {
            let root = Scratch::new();
            let vault = persistence::vault(&root.0);
            let save = |config| {
                execute(
                    &root.0,
                    &models,
                    &groups,
                    json!({"action":"save","sourceId":"a","config":config}),
                    false,
                )
            };
            let read_disk = || async {
                serde_json::from_slice::<Value>(&vault.get(ENTRY).await.unwrap().unwrap()).unwrap()
            };
            let mut config = draft(true);
            config["allowRemote"] = json!(true);
            config["accessToken"] = json!(TOKEN);
            save(config.clone()).await.unwrap();

            let mut old_disk = read_disk().await;
            assert!(old_disk["records"][0]["config"]
                .get("allowRemote")
                .is_none());
            old_disk["records"][0]["config"]["allowRemote"] = json!(legacy);
            vault
                .set(ENTRY, &serde_json::to_vec(&old_disk).unwrap())
                .await
                .unwrap();

            config["allowRemote"] = json!(!legacy);
            let saved = save(config.clone()).await.unwrap();
            config["allowRemote"] = json!({"ignored": true});
            save(config.clone()).await.unwrap();
            assert_eq!(
                read_disk().await["records"][0]["config"]["allowRemote"],
                legacy
            );
            assert!(saved["config"].get("allowRemote").is_none());
            let request = json!({"action":"list","sourceId":"a"});
            let local = execute(&root.0, &models, &groups, request.clone(), false)
                .await
                .unwrap();
            let remote = execute(&root.0, &models, &groups, request, true)
                .await
                .unwrap();
            assert_eq!(remote, local);
            assert_eq!(remote[0]["sourceId"], "a");
            assert!(remote[0].get("allowRemote").is_none());
            for secret in [KEY_A, TOKEN, SCRIPT, "test-user"] {
                assert!(!remote.to_string().contains(secret));
            }

            let (edited_models, edited_groups) = models_and_groups(&[(&["a"], KEY_B, None)]);
            execute(
                &root.0,
                &edited_models,
                &edited_groups,
                json!({"action":"get","sourceId":"a"}),
                false,
            )
            .await
            .unwrap();
            let revoked = read_disk().await;
            assert_eq!(revoked["records"][0]["revoked"], true);
            assert!(revoked["records"][0]["config"].get("allowRemote").is_none());
            config["allowRemote"] = json!(true);
            save(config).await.unwrap();
            assert!(read_disk().await["records"][0]["config"]
                .get("allowRemote")
                .is_none());
        }
    });
}

#[test]
fn remote_editor_and_disabled_sources_are_denied() {
    offline(async {
        let root = Scratch::new();
        let (models, groups) = models_and_groups(&[(&["a"], KEY_A, None)]);
        for action in ["get", "save", "test"] {
            assert!(execute(
                &root.0,
                &models,
                &groups,
                json!({"action":action,"sourceId":"a","config":draft(true)}),
                true
            )
            .await
            .is_err());
        }
        execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"save","sourceId":"a","config":draft(false)}),
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            execute(&root.0, &models, &groups, json!({"action":"list"}), true)
                .await
                .unwrap(),
            json!([])
        );
        assert!(execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"refresh","sourceId":"a"}),
            true
        )
        .await
        .is_err());
    });
}

#[test]
fn waiting_refresh_drops_persisted_grant_changed_by_another_process() {
    offline(async {
        let root = Scratch::new();
        let (models, groups) = models_and_groups(&[(&["a"], KEY_A, None)]);
        execute(
            &root.0,
            &models,
            &groups,
            json!({"action":"save","sourceId":"a","config":draft(true)}),
            false,
        )
        .await
        .unwrap();
        let runtime = cache::runtime(tokio::fs::canonicalize(&root.0).await.unwrap());
        let vault = persistence::vault(&root.0);
        let key = runtime.lock().await.rows[0].key;
        let load = || std::future::ready(Ok((models.clone(), groups.clone())));
        let initial = project_after_refresh(&vault, &runtime, vec![key], true, load())
            .await
            .unwrap();
        assert_eq!(initial[0]["sourceId"], "a");

        // Simulate a different process committing without updating this cache.
        let writer = persistence::vault(&root.0);
        {
            let _lock = writer.update_lock().await.unwrap();
            let mut store = Store::load(&writer).await.unwrap();
            let sources = sources(&models, &groups).unwrap();
            let mut config = store.records[0].config.clone();
            config.enabled = false;
            store.save(&sources[0], Some(0), config).unwrap();
            store.commit(&writer).await.unwrap();
        }
        assert_eq!(runtime.lock().await.project(&[key], true), initial);
        assert_eq!(
            project_after_refresh(&vault, &runtime, vec![key], true, load())
                .await
                .unwrap(),
            json!([])
        );
    });
}

#[test]
fn waiting_refresh_drops_edited_and_deleted_bindings_but_keeps_unchanged_sources() {
    offline(async {
        let root = Scratch::new();
        let (models, groups) = models_and_groups(&[
            (&["edited"], KEY_A, None),
            (&["deleted"], KEY_A, None),
            (&["untouched"], KEY_A, None),
        ]);
        for id in ["edited", "deleted", "untouched"] {
            execute(
                &root.0,
                &models,
                &groups,
                json!({"action":"save","sourceId":id,"config":draft(true)}),
                false,
            )
            .await
            .unwrap();
        }
        let runtime = cache::runtime(tokio::fs::canonicalize(&root.0).await.unwrap());
        let keys: Vec<_> = runtime
            .lock()
            .await
            .rows
            .iter()
            .map(|row| row.key)
            .collect();
        assert_eq!(keys.len(), 3);
        let vault = persistence::vault(&root.0);

        // Only model settings changed. No other usage call updated the cache or vault.
        let current =
            models_and_groups(&[(&["edited"], KEY_B, None), (&["untouched"], KEY_A, None)]);
        let rows = project_after_refresh(
            &vault,
            &runtime,
            keys,
            true,
            std::future::ready(Ok(current)),
        )
        .await
        .unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["sourceId"], "untouched");
        assert_eq!(rows[0]["state"], "pending");
        let store = Store::load(&vault).await.unwrap();
        assert!(store.records[0].revoked);
        assert!(store.records[1].revoked);
        assert!(!store.records[2].revoked);
    });
}

#[test]
fn trial_projection_only_includes_allowed_items_and_redacts_known_credentials() {
    let config = Config {
        access_token: TOKEN.into(),
        ..Config::default()
    };
    let result = run_query(
        Ok(json!({
            "items":[{"remaining":0,"unit":"%","planName":KEY_A,"unexpected":TOKEN}],
            "raw": format!("{{\"value\":\"{TOKEN}\"}}")
        })),
        KEY_A,
        &config,
    );
    let Ok(result) = result else {
        panic!("expected a projected trial")
    };
    assert_eq!(
        result.items,
        vec![json!({"remaining":0,"unit":"%","planName":"[redacted]"})]
    );
    assert!(!result.raw.contains(TOKEN));
}
