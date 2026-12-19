//! Desktop command and event adapters for JBots tasks.

use crate::host::{HostHandle, HostTransportAdapter, State};
use openbitfun_core::agentic::coordination::ConversationCoordinator;
use openbitfun_core::agentic::core::{SessionAgentRouteOwner, SessionKind};
use openbitfun_core::agentic::workspace::WorkspaceBackend;
use openbitfun_core::agentic::{jbots_tasks_for_owner, subscribe_jbots_tasks};
use openbitfun_core::service::workspace::WorkspaceKind;
use openbitfun_core_types::product_identity::product_id;
use openbitfun_transport::TransportAdapter;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::broadcast::error::RecvError;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JbotsListTasksRequest {
    pub session_id: String,
}

// @backend-command
pub async fn jbots_list_tasks(
    coordinator: State<'_, Arc<ConversationCoordinator>>,
    request: JbotsListTasksRequest,
) -> Result<Vec<Value>, String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("sessionId is required".into());
    }

    let unsupported = || "JBots tasks require a local JBots Claw assistant session".to_string();
    if product_id() != "jbots" {
        return Err(unsupported());
    }

    let sessions = coordinator.get_session_manager();
    let session = sessions.get_session(session_id).ok_or_else(unsupported)?;
    if session.kind != SessionKind::Standard
        || session.agent_type != "Claw"
        || session.config.agent_route_owner != SessionAgentRouteOwner::Local
        || session.config.is_remote_workspace()
        || !sessions.should_persist_session_id(session_id)
    {
        return Err(unsupported());
    }
    if !sessions
        .resolve_session_workspace_binding(session_id)
        .await
        .is_some_and(|binding| {
            binding.session_identity.workspace_kind == WorkspaceKind::Assistant
                && matches!(binding.backend, WorkspaceBackend::Local)
        })
    {
        return Err(unsupported());
    }
    coordinator
        .ensure_session_runtime_ownership(session_id, None)
        .map_err(|error| error.to_string())?;

    Ok(jbots_tasks_for_owner(session_id))
}

pub(crate) fn start_task_events(host: &HostHandle) {
    if product_id() != "jbots" {
        return;
    }
    let transport = HostTransportAdapter::new(host.clone());
    let mut changes = subscribe_jbots_tasks();
    tokio::spawn(async move {
        loop {
            match changes.recv().await {
                Ok(payload) => {
                    if let Err(error) = transport.emit_generic("jbots://task-changed", payload).await
                    {
                        log::warn!("Failed to publish JBots task change: {}", error);
                    }
                }
                Err(RecvError::Lagged(count)) => {
                    log::warn!("JBots task event bridge lagged by {} messages", count);
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}
