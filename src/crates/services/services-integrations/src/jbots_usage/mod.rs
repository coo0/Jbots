//! JBots provider usage settings and demand-driven snapshots. Host adapters
//! supply the current local model settings and authorize the calling device.
mod cache;
mod engine;
mod persistence;
mod templates;

use cache::{Fault, Key, Row};
use persistence::Store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

const SOURCE_UNAVAILABLE: &str = "Usage source is unavailable";
const MAX_CODE: usize = 32 * 1024;
const MAX_RAW: usize = 8 * 1024;
const MAX_ITEMS: usize = 24;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub enabled: bool,
    pub template: String,
    pub code: String,
    pub timeout: u64,
    pub interval: u64,
    pub display: String,
    pub threshold: Option<f64>,
    pub user_id: String,
    pub access_token: String,
    // Disk-only rollback compatibility; never used for current authorization.
    #[serde(rename = "allowRemote", skip_serializing_if = "Option::is_none")]
    legacy_allow_remote: Option<bool>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            template: "custom".into(),
            code: String::new(),
            timeout: 10,
            interval: 5,
            display: "auto".into(),
            threshold: None,
            user_id: String::new(),
            access_token: String::new(),
            legacy_allow_remote: None,
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Action {
    Get,
    Save,
    Test,
    List,
    Refresh,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    action: Action,
    source_id: Option<String>,
    config: Option<Value>,
}

struct Source<'a> {
    source_id: &'a str,
    model_ids: Vec<String>,
    instance: Option<String>,
    connection: String,
    name: String,
    base_url: &'a str,
    api_key: &'a str,
    supported: bool,
}

fn sources<'a>(models: &'a Value, groups: &'a Value) -> Result<Vec<Source<'a>>, String> {
    let by_id = |entries: &'a [Value]| -> HashMap<&'a str, &'a Value> {
        entries
            .iter()
            .filter_map(|model| Some((model["id"].as_str()?, model)))
            .collect()
    };
    let models = by_id(models.as_array().ok_or("Invalid usage model settings")?);
    let projected = groups["models"].as_array().map(|entries| by_id(entries));
    let providers = groups["providers"]
        .as_array()
        .ok_or("Invalid usage provider settings")?;
    providers
        .iter()
        .map(|group| {
            let source_id = group["sourceId"].as_str().ok_or(SOURCE_UNAVAILABLE)?;
            let mut model_ids = group["modelIds"]
                .as_array()
                .ok_or(SOURCE_UNAVAILABLE)?
                .iter()
                .map(|id| id.as_str().map(str::to_owned).ok_or(SOURCE_UNAVAILABLE))
                .collect::<Result<Vec<_>, _>>()?;
            if !model_ids.iter().any(|id| id == source_id)
                || model_ids.iter().any(|id| !models.contains_key(id.as_str()))
            {
                return Err(SOURCE_UNAVAILABLE.into());
            }
            model_ids.sort_unstable();
            model_ids.dedup();
            let model = models.get(source_id).ok_or(SOURCE_UNAVAILABLE)?;
            let base_url = model["base_url"].as_str().unwrap_or_default().trim();
            let api_key = model["api_key"].as_str().unwrap_or_default();
            let url = url::Url::parse(base_url).ok().filter(|url| {
                base_url.len() <= 2048
                    && base_url.starts_with("https://")
                    && !base_url.contains(['\\', '@'])
                    && !base_url.chars().any(char::is_whitespace)
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            });
            let supported = url.is_some()
                && model["auth"]["type"]
                    .as_str()
                    .is_none_or(|auth| auth == "api_key")
                && model_ids.iter().any(|id| {
                    projected.as_ref().is_none_or(|view| {
                        view.get(id.as_str())
                            .is_some_and(|model| model["unavailableReason"].is_null())
                    })
                });
            let instance = model["metadata"]["provider_instance_id"]
                .as_str()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            // Include connection/auth fields, not the identity or name of the
            // representative model. The digest never leaves the service/store.
            let connection = format!(
                "{:x}",
                Sha256::digest(
                    json!([
                        base_url,
                        api_key,
                        model["provider"],
                        model["auth"],
                        model["custom_headers"],
                        model["custom_headers_mode"],
                        model["custom_request_body"],
                        model["custom_request_body_mode"],
                        model["skip_ssl_verify"],
                        model["responses_defaults"],
                        model["metadata"]["model_source"],
                    ])
                    .to_string()
                    .as_bytes()
                )
            );
            let name = group["name"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| url.as_ref().and_then(url::Url::host_str))
                .unwrap_or("Provider")
                .to_owned();
            Ok(Source {
                source_id,
                model_ids,
                instance,
                connection,
                name,
                base_url,
                api_key,
                supported,
            })
        })
        .collect()
}

/// Read or update a local usage editor, test a local draft, or project current
/// snapshots. List starts due work without waiting; refresh joins shared work.
pub async fn execute<F>(
    root: &Path,
    load_sources: impl Fn() -> F,
    request: Value,
    remote: bool,
) -> Result<Value, String>
where
    F: Future<Output = Result<(Value, Value), String>>,
{
    let request: Request = serde_json::from_value(request).map_err(|_| "Invalid usage request")?;
    let viewing = matches!(request.action, Action::List | Action::Refresh);
    if remote && !viewing {
        return Err("Usage configuration and testing are local only".into());
    }
    if (!viewing && request.source_id.is_none()) || (viewing && request.config.is_some()) {
        return Err("Invalid usage request".into());
    }
    let vault = persistence::vault(root);
    let _lock = vault
        .update_lock()
        .await
        .map_err(|_| "Usage settings are unavailable")?;
    let (models, groups) = load_sources().await?;
    let sources = sources(&models, &groups)?;
    let runtime = cache::runtime(
        tokio::fs::canonicalize(root)
            .await
            .map_err(|_| "Usage settings are unavailable")?,
    );
    let mut state = runtime.lock().await;
    let (mut store, mut assigned) = match Store::load_reconciled(&vault, &sources).await {
        Ok(loaded) => loaded,
        Err(error) => {
            state.update(Vec::new(), Vec::new());
            return Err(error);
        }
    };
    update_snapshot(&mut state, &sources, &store, &assigned);
    let selected = request
        .source_id
        .as_deref()
        .map(|id| {
            sources
                .iter()
                .position(|source| {
                    source.source_id == id || source.model_ids.iter().any(|member| member == id)
                })
                .ok_or(SOURCE_UNAVAILABLE)
        })
        .transpose()?;

    if viewing {
        let mut keys = Vec::new();
        let mut waiters = Vec::new();
        for (i, source) in sources.iter().enumerate() {
            if selected.is_some_and(|index| index != i) {
                continue;
            }
            let Some(record) = assigned[i].map(|index| &store.records[index]) else {
                continue;
            };
            let config = &record.config;
            if !config.enabled || (remote && record.revoked) {
                continue;
            }
            let key = Key(record.id, record.revision);
            keys.push(key);
            if source.supported && !record.revoked {
                if let Some(done) = state.schedule(
                    &runtime,
                    key,
                    source.base_url,
                    source.api_key,
                    config,
                    request.action == Action::Refresh,
                ) {
                    waiters.push(done);
                }
            }
        }
        if selected.is_some() && keys.is_empty() {
            return Err(SOURCE_UNAVAILABLE.into());
        }
        if request.action == Action::List || waiters.is_empty() {
            return Ok(state.project(&keys, remote));
        }
        drop(state);
        drop(_lock);
        for mut done in waiters {
            let _ = done.changed().await;
        }
        return project_after_refresh(&vault, &runtime, keys, remote, load_sources()).await;
    }

    let i = selected.ok_or(SOURCE_UNAVAILABLE)?;
    let source = &sources[i];
    let choices = templates::templates(if source.supported {
        source.base_url
    } else {
        ""
    });
    let default = || Config {
        template: choices
            .first()
            .and_then(|item| item["id"].as_str())
            .unwrap_or("custom")
            .into(),
        code: choices
            .first()
            .and_then(|item| item["code"].as_str())
            .unwrap_or_default()
            .into(),
        ..Config::default()
    };
    let current = assigned[i].map(|index| &store.records[index].config);
    if request.action == Action::Get {
        return Ok(editor(
            &current.cloned().unwrap_or_else(default),
            choices,
            source.api_key,
        ));
    }

    let mut draft = request.config.ok_or("Usage config is required")?;
    if let Some(fields) = draft.as_object_mut() {
        fields.remove("allowRemote");
    }
    // The write-only token is retained only when the caller omits the field.
    // An explicit empty string clears it. A revoked binding has no token left.
    let keep_token = draft.get("accessToken").is_none();
    let keep_user = draft.get("userId").is_none();
    let mut config: Config = serde_json::from_value(draft).map_err(|_| "Invalid usage config")?;
    if let Some(current) = current {
        if keep_token {
            config.access_token.clone_from(&current.access_token);
        }
        if keep_user {
            config.user_id.clone_from(&current.user_id);
        }
    }
    let testing = request.action == Action::Test;
    validate_config(&config, source, testing)?;
    if !testing {
        let index = store.save(source, assigned[i], config)?;
        store.commit(&vault).await?;
        assigned[i] = Some(index);
        update_snapshot(&mut state, &sources, &store, &assigned);
        return Ok(editor(
            &store.records[index].config,
            choices,
            source.api_key,
        ));
    }

    let generation = state.generation.clone();
    drop(state);
    drop(_lock);
    let _slot = cache::QUERY_SLOTS
        .acquire()
        .await
        .map_err(|_| "Usage queries are unavailable")?;
    if !Arc::ptr_eq(&generation, &runtime.lock().await.generation) {
        return Err("Usage settings changed; test again".into());
    }
    let result = engine::query(source.base_url, source.api_key, &config).await;
    if !Arc::ptr_eq(&generation, &runtime.lock().await.generation) {
        return Err("Usage settings changed; test again".into());
    }
    let outcome = run_query(result, source.api_key, &config).map_err(Fault::message)?;
    Ok(json!({"items": outcome.items, "raw": outcome.raw}))
}

async fn project_after_refresh(
    vault: &openbitfun_services_core::credential_vault::CredentialVault,
    runtime: &cache::Runtime,
    keys: Vec<Key>,
    remote: bool,
    load_sources: impl Future<Output = Result<(Value, Value), String>>,
) -> Result<Value, String> {
    // Model settings and the usage vault can change independently while waiting.
    // Reconcile both before projecting the original keys; never schedule again.
    let _lock = vault
        .update_lock()
        .await
        .map_err(|_| "Usage settings are unavailable")?;
    let (models, groups) = load_sources.await?;
    let sources = sources(&models, &groups)?;
    let (store, assigned) = Store::load_reconciled(vault, &sources).await?;
    let mut state = runtime.lock().await;
    update_snapshot(&mut state, &sources, &store, &assigned);
    Ok(state.project(&keys, remote))
}

fn update_snapshot(
    state: &mut cache::State,
    sources: &[Source<'_>],
    store: &Store,
    assigned: &[Option<usize>],
) {
    let mut rows = Vec::new();
    let mut bindings = Vec::new();
    for (source, index) in sources.iter().zip(assigned) {
        let record = index.map(|i| &store.records[i]);
        let key = record.map(|record| Key(record.id, record.revision));
        bindings.push((
            source.source_id.to_owned(),
            source.connection.clone(),
            source.supported,
            key,
        ));
        if let Some((record, key)) = record.zip(key).filter(|(record, _)| record.config.enabled) {
            let config = &record.config;
            let blocked = if !source.supported {
                Some("unsupported")
            } else if record.revoked {
                Some("auth")
            } else {
                None
            };
            rows.push(Row {
                key,
                source_id: source.source_id.to_owned(),
                model_ids: source.model_ids.clone(),
                name: redact(&source.name, &credentials(source.api_key, config), 256),
                template: redact(&config.template, &credentials(source.api_key, config), 64),
                interval: config.interval,
                display: config.display.clone(),
                threshold: config.threshold,
                blocked,
            });
        }
    }
    state.update(rows, bindings);
}

fn validate_config(config: &Config, source: &Source<'_>, testing: bool) -> Result<(), String> {
    if config.code.len() > MAX_CODE
        || config.template.is_empty()
        || config.template.len() > 64
        || config.user_id.len() > 256
        || config.access_token.len() > 4096
        || !(1..=30).contains(&config.timeout)
        || config.interval > 1440
        || !matches!(config.display.as_str(), "auto" | "hide")
            && config
                .display
                .parse::<usize>()
                .map_or(true, |i| i >= MAX_ITEMS)
        || config
            .threshold
            .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        return Err("Invalid usage config limits".into());
    }
    if [source.api_key, config.access_token.as_str()]
        .into_iter()
        .any(|secret| secret.len() >= 8 && config.code.contains(secret))
    {
        return Err("Use credential placeholders instead of literal credentials".into());
    }
    if testing || config.enabled {
        if !source.supported {
            return Err(Fault::Unsupported.message().into());
        }
        engine::validate(config).map_err(|_| "Invalid usage script")?;
    }
    Ok(())
}

fn editor(config: &Config, templates: Vec<Value>, api_key: &str) -> Value {
    let secrets = [api_key, config.access_token.as_str()];
    let templates: Vec<_> = templates
        .into_iter()
        .map(|t| {
            json!({
                "id": redact(t["id"].as_str().unwrap_or_default(), &secrets, 64),
                "code": redact(t["code"].as_str().unwrap_or_default(), &secrets, MAX_CODE),
                "sample": redact(t["sample"].as_str().unwrap_or_default(), &secrets, MAX_RAW),
            })
        })
        .collect();
    json!({"config": {
        "enabled": config.enabled, "template": redact(&config.template, &secrets, 64),
        "code": redact(&config.code, &secrets, MAX_CODE), "timeout": config.timeout,
        "interval": config.interval, "display": config.display, "threshold": config.threshold,
        "userId": redact(&config.user_id, &secrets, 256), "hasToken": !config.access_token.is_empty(),
    }, "templates": templates})
}

struct Outcome {
    items: Vec<Value>,
    raw: String,
}

fn run_query(
    result: Result<Value, String>,
    api_key: &str,
    config: &Config,
) -> Result<Outcome, Fault> {
    let response = result.map_err(|error| Fault::from_engine(&error))?;
    let secrets = credentials(api_key, config);
    let items = response["items"].as_array().ok_or(Fault::Failed)?;
    let mut projected = Vec::new();
    for item in items.iter().take(MAX_ITEMS) {
        if item["isValid"].as_bool() == Some(false) {
            return Err(Fault::Auth);
        }
        let mut fields = Map::new();
        for key in ["planName", "unit", "extra"] {
            if let Some(value) = item[key].as_str() {
                fields.insert(key.into(), json!(redact(value, &secrets, 512)));
            }
        }
        for key in ["remaining", "total", "used", "resetsAt"] {
            if item[key].is_number() {
                fields.insert(key.into(), item[key].clone());
            }
        }
        if !fields.is_empty() {
            projected.push(Value::Object(fields));
        }
    }
    if projected.is_empty() {
        return Err(Fault::Failed);
    }
    Ok(Outcome {
        items: projected,
        raw: redact(
            response["raw"].as_str().unwrap_or_default(),
            &secrets,
            MAX_RAW,
        ),
    })
}

fn credentials<'a>(api_key: &'a str, config: &'a Config) -> [&'a str; 3] {
    [api_key, &config.access_token, &config.user_id]
}

fn redact(value: &str, secrets: &[&str], max: usize) -> String {
    let mut text = value.to_owned();
    let mut secrets: Vec<_> = secrets
        .iter()
        .copied()
        .filter(|secret| !secret.is_empty())
        .collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in secrets {
        if secret.len() >= 8 || text == secret {
            text = text.replace(secret, "[redacted]");
        } else {
            // Avoid corrupting code or labels for short numeric IDs and keys.
            let matches: Vec<_> = text
                .match_indices(secret)
                .filter_map(|(start, _)| {
                    let end = start + secret.len();
                    let left = text[..start].chars().next_back();
                    let right = text[end..].chars().next();
                    (!left.is_some_and(char::is_alphanumeric)
                        && !right.is_some_and(char::is_alphanumeric))
                    .then_some(start..end)
                })
                .collect();
            for range in matches.into_iter().rev() {
                text.replace_range(range, "[redacted]");
            }
        }
    }
    text.truncate(text.floor_char_boundary(max.min(text.len())));
    text
}

#[cfg(test)]
mod tests;
