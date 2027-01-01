//! Native execution-host wiring. This module grants no authority to OBP,
//! agents, bots, or a request carrying a claimed user/workspace identity.

use super::{
    team_command_on, team_host_on, wire, ProjectKey, TeamError, TeamHost, TeamHostAuthority,
    TeamProjectLookup, TeamResult, TeamUserScope, NON_GIT_PROJECT,
};
use crate::agentic::coordination::{ConversationCoordinator, DialogScheduler};
use openbitfun_events::EventEmitter;
use serde_json::Value;
use std::{path::Path, sync::Arc};

tokio::task_local! {
    static LOCAL_TEAM_SESSION: String;
}

/// Enter only from a verified native user interaction, never an OBP handler.
pub async fn local_team_command_on(
    coordinator: &Arc<ConversationCoordinator>,
    scheduler: &Arc<DialogScheduler>,
    session_id: &str,
    request: Value,
) -> Result<Value, String> {
    LOCAL_TEAM_SESSION
        .scope(
            session_id.to_owned(),
            team_command_on(coordinator, scheduler, session_id, request),
        )
        .await
}

/// A native OS user owns this product profile; a NAS account is not required.
/// The device ID is persisted independently of the current login session.
#[cfg(feature = "remote-connect")]
pub fn mount_local_team(
    coordinator: Arc<ConversationCoordinator>,
    scheduler: Arc<DialogScheduler>,
    data_dir: &Path,
    emitter: Arc<dyn EventEmitter>,
) -> TeamResult<Arc<TeamHost>> {
    let owner_runtime_id = crate::service::remote_connect::DeviceIdentity::from_current_machine()
        .map_err(|error| TeamError::Adapter(error.to_string()))?
        .device_id;
    let authority = Arc::new(LocalTeamAuthority {
        coordinator: coordinator.clone(),
        scheduler: scheduler.clone(),
        owner_runtime_id: owner_runtime_id.clone(),
    });
    wire(
        coordinator,
        scheduler,
        owner_runtime_id,
        &data_dir.join("jbots-team"),
        authority,
        emitter,
    )
}

/// True when a saved, owned local project has no active supervisor.
/// This is advisory only: activation still validates the session and enforces
/// uniqueness in the transaction. Call only from a verified native shell.
pub async fn local_team_availability(
    coordinator: &Arc<ConversationCoordinator>,
    scheduler: &Arc<DialogScheduler>,
    workspace_id: &str,
) -> Result<bool, String> {
    local_team_project_lookup_on(coordinator, scheduler, workspace_id)
        .await
        .map(|team| team.is_none())
}

/// Read the active supervisor locator without a session ID or transcript load.
/// Call only at the same verified native-shell boundary as local_team_command_on.
/// The input selects a saved local workspace, never a filesystem path.
pub async fn local_team_project_lookup_on(
    coordinator: &Arc<ConversationCoordinator>,
    scheduler: &Arc<DialogScheduler>,
    workspace_id: &str,
) -> Result<Option<TeamProjectLookup>, String> {
    let host = team_host_on(coordinator, scheduler).map_err(|error| error.to_string())?;
    let workspace = owned_local_workspace(coordinator, workspace_id)
        .await
        .map_err(|error| error.to_string())?;
    let project_id = workspace.project_workspace_id()?;
    if project_id != workspace.id {
        let project = owned_local_workspace(coordinator, project_id)
            .await
            .map_err(|error| error.to_string())?;
        if project.project_workspace_id()? != project_id {
            return Err(TeamError::Denied("canonical local project required").to_string());
        }
    }
    host.service()
        .project_team(host.owner_runtime_id(), project_id)
        .map(|found| found.map(|(_, lookup)| lookup))
        .map_err(|error| error.to_string())
}

pub(super) async fn owned_local_workspace(
    coordinator: &ConversationCoordinator,
    workspace_id: &str,
) -> TeamResult<crate::service::workspace::WorkspaceInfo> {
    if workspace_id.trim().is_empty() {
        return Err(TeamError::Invalid("workspace ID"));
    }
    let manager = coordinator.get_session_manager();
    let workspaces = manager
        .storage
        .workspaces
        .current()
        .ok_or(TeamError::Unavailable("workspace service"))?;
    let workspace = workspaces
        .require_workspace(workspace_id)
        .await
        .map_err(|error| TeamError::Adapter(error.to_string()))?;
    if workspace.workspace_kind != openbitfun_core_types::WorkspaceKind::Normal {
        return Err(TeamError::Denied("Team requires an owned local project"));
    }
    coordinator
        .ensure_runtime_ownership(&workspace.root_path, None, None)
        .map_err(|error| TeamError::Adapter(error.to_string()))?;
    Ok(workspace)
}

struct LocalTeamAuthority {
    coordinator: Arc<ConversationCoordinator>,
    scheduler: Arc<DialogScheduler>,
    owner_runtime_id: String,
}

#[async_trait::async_trait]
impl TeamHostAuthority for LocalTeamAuthority {
    async fn authorize_user(&self, session_id: &str) -> TeamResult<TeamUserScope> {
        if !LOCAL_TEAM_SESSION
            .try_with(|id| id == session_id)
            .unwrap_or(false)
        {
            return Err(TeamError::Denied("Team requires a verified local user"));
        }
        let manager = self.coordinator.get_session_manager();
        let binding = manager
            .resolve_session_workspace_binding(session_id)
            .await
            .ok_or(TeamError::NotFound("session workspace binding"))?;
        if binding.is_remote() {
            return Err(TeamError::Denied("Team requires an owned local workspace"));
        }
        let project_id = binding
            .project_workspace_id
            .as_deref()
            .ok_or(TeamError::Denied("canonical workspace ID required"))?;
        let workspace = owned_local_workspace(&self.coordinator, project_id).await?;
        if workspace
            .project_workspace_id()
            .map_err(TeamError::Adapter)?
            != project_id
        {
            return Err(TeamError::Denied("canonical local project required"));
        }
        // The host rechecks the real binding from the session header and
        // durable metadata. Request fields do not select storage or grant authority.
        let host = team_host_on(&self.coordinator, &self.scheduler)?;
        let project = match host
            .service()
            .project_team(&self.owner_runtime_id, project_id)?
        {
            Some((key, _)) => key,
            None => ProjectKey {
                owner_runtime_id: self.owner_runtime_id.clone(),
                canonical_workspace_id: project_id.to_owned(),
                repo_identity: repository_identity(&workspace.root_path).await,
            },
        };
        Ok(TeamUserScope {
            project,
            actor_id: format!("local:{}", self.owner_runtime_id),
        })
    }
}

pub(super) async fn repository_identity(root: &Path) -> String {
    #[cfg(feature = "git")]
    if let Ok(canonical) = tokio::fs::canonicalize(root).await {
        if let Ok(repo) =
            openbitfun_services_integrations::git::GitService::resolve_worktree_repository(
                &canonical,
            )
            .await
        {
            if repo.query_path == canonical {
                if let Some(identity) = repo.common_git_dir.to_str() {
                    return identity.to_owned();
                }
            }
        }
    }
    let _ = root;
    NON_GIT_PROJECT.to_owned()
}
