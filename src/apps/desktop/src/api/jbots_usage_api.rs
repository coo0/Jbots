//! JBots desktop host wiring for provider usage. The service owns storage and projections.

use crate::api::app_state::AppState;
use crate::backend_protocol::ffi::local_shell_command;
use crate::host::{HostHandle, State};
use openbitfun_core::service::config::settings_mutations::model_providers;
use openbitfun_core::service::config::types::MediaConfig;
use openbitfun_services_integrations::{jbots_usage, remote_connect::device};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const CAPABILITY: &str = "jbots_usage_v1";
pub(crate) const SETTINGS_COMMAND: &str = "jbots_usage_settings";
pub(crate) const LIST_COMMAND: &str = "jbots_usage_list";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JbotsUsageRequest {
    action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    config: Option<Value>,
}

// @backend-command
pub async fn jbots_usage_settings(
    app: HostHandle,
    state: State<'_, AppState>,
    request: JbotsUsageRequest,
) -> Result<Value, String> {
    require_jbots(SETTINGS_COMMAND)?;
    if !is_local_settings(app.native().shell().attached()) {
        return Err("forbidden_for_scope: usage settings require the local desktop shell".into());
    }
    if !matches!(request.action.as_str(), "get" | "save" | "test") {
        return Err("Invalid usage settings action".into());
    }
    execute(&state, request, false).await
}

// @backend-command
pub async fn jbots_usage_list(
    state: State<'_, AppState>,
    request: JbotsUsageRequest,
) -> Result<Value, String> {
    require_jbots(LIST_COMMAND)?;
    if !matches!(request.action.as_str(), "list" | "refresh") || request.config.is_some() {
        return Err("Invalid usage list request".into());
    }
    let remote = list_is_remote();
    require_remote_access(remote)?;
    let result = execute(&state, request, remote).await;
    // A refresh may be waiting on a provider when inbound control is revoked.
    require_remote_access(remote)?;
    result
}

fn is_local_settings(shell_attached: bool) -> bool {
    shell_attached && local_shell_command(SETTINGS_COMMAND)
}

fn list_is_remote() -> bool {
    // An inline Fleet call on this host keeps its native FFI scope. A
    // forwarded call arrives on a separate OBP task without that scope.
    !local_shell_command(LIST_COMMAND)
}

fn require_jbots(command: &str) -> Result<(), String> {
    if !crate::jbots::enabled() {
        return Err(format!(
            "unsupported_in_native_host: {command} requires JBots"
        ));
    }
    Ok(())
}

fn require_remote_access(remote: bool) -> Result<(), String> {
    if remote && !device::remote_control_allowed().unwrap_or(false) {
        return Err("forbidden_for_scope: remote control is disabled on this device".into());
    }
    Ok(())
}

async fn execute(
    state: &AppState,
    request: JbotsUsageRequest,
    remote: bool,
) -> Result<Value, String> {
    let root = openbitfun_core::infrastructure::try_get_path_manager_arc()
        .map_err(|_| "Usage storage is unavailable")?
        .user_data_dir()
        .join("jbots-usage");
    let request = serde_json::to_value(request).map_err(|_| "Invalid usage request")?;
    jbots_usage::execute(&root, || load_sources(state), request, remote).await
}

async fn load_sources(state: &AppState) -> Result<(Value, Value), String> {
    let models: Value = state
        .config_service
        .get_config(Some("ai.models"))
        .await
        .map_err(|_| "Usage model settings are unavailable")?;
    let media: MediaConfig = state
        .config_service
        .get_config(Some("media"))
        .await
        .map_err(|_| "Usage model settings are unavailable")?;
    let groups = model_providers::settings_view(&models, &media)
        .map_err(|_| "Usage model settings are unavailable")?;
    Ok((models, groups))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_attached_shell_does_not_make_an_unscoped_call_local() {
        assert!(!is_local_settings(true));
        assert!(list_is_remote());
    }

    #[test]
    fn usage_request_passes_camel_case_fields_to_the_service() {
        for wire in [
            json!({"action": "list"}),
            json!({"action": "refresh", "sourceId": "provider"}),
            json!({"action": "test", "sourceId": "provider", "config": {"enabled": true}}),
        ] {
            let request: JbotsUsageRequest = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), wire);
        }
    }
}
