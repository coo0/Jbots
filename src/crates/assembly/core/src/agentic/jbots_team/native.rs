use super::*;
use crate::agentic::{
    coordination::{ConversationCoordinator, DialogScheduler},
    core::{Session, SessionAgentRouteOwner, SessionConfig, SessionKind},
    session_policy::{is_acp_mode_id, is_assistant_mode_id},
};
use crate::service::session::{SessionMetadata, SessionStatus};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Scheduler/permission seam, deliberately separate from creating real
/// sessions. Do not implement start with an unrestricted ordinary chat send:
/// the runtime must fence admissions, obtain a durable turn receipt and bind
/// an isolated execution/permission policy for the specific task attempt.
#[async_trait]
pub trait TeamTurnPort: Send + Sync {
    /// Verify the canonical project identity, executing runtime and repository
    /// binding against an actual Session, including aliases/remote ownership.
    async fn verify_project(&self, project: &ProjectKey, session: &Session) -> TeamResult<()>;
    /// Refresh optional execution resources after the worker verifies the lead.
    async fn prepare_project(&self, _project: &ProjectKey) {}
    fn supports_task(&self, project: &ProjectKey, kind: TaskKind) -> bool;

    /// `Starting` may be replayed after a crash. Before admitting work, inspect
    /// the durable receipt for this operation and exact turn or fail closed if
    /// the earlier admission cannot be established.
    async fn start(&self, operation_id: &str, execution: &TaskExecution) -> TeamResult<()>;

    /// Reconcile a previously admitted turn against authoritative scheduler
    /// state after startup. Never resubmit it here. Uncertain outcomes must
    /// return an error, not Interrupted.
    async fn recover_running(&self, _execution: &TaskExecution) -> TeamResult<RunningTurnRecovery> {
        Err(TeamError::Unavailable("team turn recovery"))
    }

    async fn release(
        &self,
        operation_id: &str,
        execution: &TaskExecution,
        cancel: bool,
    ) -> TeamResult<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunningTurnRecovery {
    Live,
    Interrupted,
}

pub struct CoordinatorTeamSessions {
    coordinator: Arc<ConversationCoordinator>,
    scheduler: Arc<DialogScheduler>,
    turns: Arc<dyn TeamTurnPort>,
}

impl CoordinatorTeamSessions {
    pub fn new(
        coordinator: Arc<ConversationCoordinator>,
        scheduler: Arc<DialogScheduler>,
        turns: Arc<dyn TeamTurnPort>,
    ) -> Self {
        Self {
            coordinator,
            scheduler,
            turns,
        }
    }

    pub(super) async fn verify_binding(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<()> {
        self.header(project, session_id).await.map(|_| ())
    }

    pub(super) async fn prepare_project(&self, project: &ProjectKey, lead: &str) -> TeamResult<()> {
        self.verify_binding(project, lead).await?;
        self.turns.prepare_project(project).await;
        Ok(())
    }

    pub(super) async fn recover_running(
        &self,
        execution: &TaskExecution,
    ) -> TeamResult<RunningTurnRecovery> {
        self.load(&execution.project, &execution.member.session_id)
            .await?;
        self.turns.recover_running(execution).await
    }

    async fn header(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<(Session, PathBuf, SessionMetadata)> {
        openbitfun_core_types::validate_session_id(session_id)
            .map_err(|_| TeamError::Invalid("session ID"))?;
        let manager = self.coordinator.get_session_manager();
        let storage = match manager.committed_session_storage_path_for(session_id) {
            Some(storage) => storage,
            None if manager.get_session_state(session_id).is_some() => manager
                .require_session_storage_path(session_id)
                .await
                .map_err(adapter)?,
            None => self
                .coordinator
                .session_storage_for_reference(
                    Some(&project.canonical_workspace_id),
                    "",
                    None,
                    None,
                )
                .await
                .map_err(adapter)?,
        };
        let session = manager
            .read_session_header(Some(&storage), session_id, false)
            .await
            .map_err(adapter)?;
        if session.session_id != session_id {
            return Err(TeamError::Denied("stored session identity mismatch"));
        }
        let metadata = self.check_persisted(project, &session, &storage).await?;
        Ok((session, storage, metadata))
    }

    async fn load(&self, project: &ProjectKey, session_id: &str) -> TeamResult<Session> {
        let (_, storage, _) = self.header(project, session_id).await?;
        let manager = self.coordinator.get_session_manager();
        let session = match manager.get_session(session_id) {
            Some(session) => session,
            None => self
                .coordinator
                .restore_session_from_storage_path(&storage, session_id)
                .await
                .map_err(adapter)?,
        };
        if session.session_id != session_id {
            return Err(TeamError::Denied("stored session identity mismatch"));
        }
        self.check_persisted(project, &session, &storage).await?;
        Ok(session)
    }

    async fn check_persisted(
        &self,
        project: &ProjectKey,
        session: &Session,
        storage: &Path,
    ) -> TeamResult<SessionMetadata> {
        let manager = self.coordinator.get_session_manager();
        if manager.is_transient_session(&session.session_id)
            || session.kind != SessionKind::Standard
            || session.config.agent_route_owner != SessionAgentRouteOwner::Local
            || is_acp_mode_id(&session.agent_type)
            || is_assistant_mode_id(&session.agent_type)
        {
            return Err(TeamError::Denied(
                "a persisted native project session is required",
            ));
        }
        self.turns.verify_project(project, session).await?;
        let metadata = manager
            .load_session_metadata(storage, &session.session_id)
            .await
            .map_err(adapter)?
            .ok_or(TeamError::Denied("session has no durable metadata"))?;
        if metadata.session_id != session.session_id {
            return Err(TeamError::Denied("stored session identity mismatch"));
        }
        Ok(metadata)
    }
}

fn is_pristine(session: &Session, metadata: &SessionMetadata) -> bool {
    matches!(
        session.state,
        openbitfun_agent_runtime::session_state::SessionState::Idle
    ) && session.dialog_turn_ids.is_empty()
        && session.last_submitted_agent_type.is_none()
        && session.last_user_dialog_agent_type.is_none()
        && session.created_by.is_none()
        && metadata.status == SessionStatus::Active
        && metadata.is_standard()
        && metadata.created_by.is_none()
        && metadata.relationship.is_none()
        && metadata.deep_review_run_manifest.is_none()
        && metadata.review_target_evidence.is_none()
        && metadata.turn_count == 0
        && metadata.message_count == 0
        && metadata.tool_call_count == 0
        && metadata.last_turn.is_none()
        && metadata.last_finished_at.is_none()
        && metadata.last_submitted_agent_type.is_none()
        && metadata.last_user_dialog_agent_type.is_none()
}

fn adapter(error: impl std::fmt::Display) -> TeamError {
    TeamError::Adapter(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pristine_requires_both_live_and_durable_first_send_facts() {
        let mut session = Session::new(
            "New session".into(),
            "Claw".into(),
            SessionConfig::default(),
        );
        let mut metadata = SessionMetadata::new(
            session.session_id.clone(),
            session.session_name.clone(),
            session.agent_type.clone(),
            String::new(),
        );
        assert!(is_pristine(&session, &metadata));
        session.last_submitted_agent_type = Some(session.agent_type.clone());
        assert!(!is_pristine(&session, &metadata));
        session.last_submitted_agent_type = None;
        metadata.last_submitted_agent_type = Some(session.agent_type.clone());
        assert!(!is_pristine(&session, &metadata));
        metadata.last_submitted_agent_type = None;
        metadata.turn_count = 1;
        assert!(!is_pristine(&session, &metadata));
    }
}

#[async_trait]
impl TeamSessionPort for CoordinatorTeamSessions {
    async fn verify_session(&self, project: &ProjectKey, session_id: &str) -> TeamResult<String> {
        let session = self.load(project, session_id).await?;
        if !matches!(
            session.state,
            openbitfun_agent_runtime::session_state::SessionState::Idle
        ) {
            return Err(TeamError::Conflict("session must be idle"));
        }
        Ok(session.agent_type)
    }

    async fn verify_activation(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<String> {
        // Activation holds the scheduler admission fence. Read persisted
        // facts directly, including a turn file not yet reflected in metadata.
        let (session, storage, metadata) = self.header(project, session_id).await?;
        let manager = self.coordinator.get_session_manager();
        let persistence = manager.persistence_manager();
        if !is_pristine(&session, &metadata)
            || persistence
                .max_stored_turn_index(&storage, session_id)
                .await
                .map_err(adapter)?
                .is_some()
        {
            return Err(TeamError::Conflict(
                "activate a new empty session before its first send",
            ));
        }
        if crate::agentic::goal_mode::thread_goal_from_custom_metadata(
            metadata.custom_metadata.as_ref(),
        )
        .is_some_and(|goal| goal.is_active())
            || persistence
                .load_session_revert_state(&storage, session_id)
                .await
                .map_err(adapter)?
                .is_some()
        {
            return Err(TeamError::Conflict(
                "resolve the pending revert or active goal before Team admission",
            ));
        }
        Ok(session.agent_type)
    }

    fn lock_idle_session(&self, session_id: &str) -> TeamResult<Box<dyn Send>> {
        self.scheduler
            .try_lock_idle_session(session_id)
            .map(|guard| Box::new(guard) as Box<dyn Send>)
            .ok_or(TeamError::Conflict(
                "session must be idle and have no queued work",
            ))
    }

    async fn lock_activation_storage(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<Box<dyn Send>> {
        use futures::FutureExt;
        let manager = self.coordinator.get_session_manager();
        let mutation = manager
            .acquire_session_mutation(session_id)
            .now_or_never()
            .ok_or(TeamError::Conflict("session is being changed"))?
            .map_err(adapter)?;
        // A resident durable session already owns its process writer. A cold
        // session must take that same lease without restoring the transcript.
        let writer = if manager.get_session_state(session_id).is_none() {
            let (_, storage, _) = self.header(project, session_id).await?;
            Some(
                manager
                    .persistence_manager()
                    .lock_session_writes(&storage, session_id)
                    .map_err(adapter)?,
            )
        } else {
            None
        };
        Ok(Box::new((mutation, writer)))
    }

    async fn ensure_member(
        &self,
        project: &ProjectKey,
        lead: &RoleBinding,
        member: &Member,
    ) -> TeamResult<()> {
        let lead = self.load(project, &lead.session_id).await?;
        let source = &lead.config;
        let workspace_id = &project.canonical_workspace_id;
        let workspace =
            super::bootstrap::owned_local_workspace(&self.coordinator, workspace_id).await?;
        if workspace.project_workspace_id().map_err(adapter)? != workspace_id.as_str() {
            return Err(TeamError::Denied(
                "member must use the canonical project workspace",
            ));
        }
        let root = workspace
            .root_path
            .to_str()
            .ok_or(TeamError::Invalid("project workspace path"))?;
        let connection = workspace.filesystem_connection_id().map_err(adapter)?;
        let ssh_host = connection.and(source.remote_ssh_host.as_deref());
        let storage = self
            .coordinator
            .session_storage_for_reference(Some(workspace_id), root, connection, ssh_host)
            .await
            .map_err(adapter)?;
        let session_id = &member.binding.session_id;
        let manager = self.coordinator.get_session_manager();
        let creator = format!("jbots-team-member:{}", member.id);
        let session = if let Some(session) = manager.get_session(session_id) {
            session
        } else if manager
            .load_session_metadata(&storage, session_id)
            .await
            .map_err(adapter)?
            .is_some()
        {
            self.coordinator
                .restore_session_for_workspace_reference(
                    Some(workspace_id),
                    root,
                    connection,
                    ssh_host,
                    session_id,
                )
                .await
                .map_err(adapter)?
        } else {
            self.coordinator
                .create_session_with_workspace_and_creator(
                    Some(session_id.clone()),
                    member.name.clone(),
                    lead.agent_type.clone(),
                    SessionConfig {
                        workspace_id: Some(workspace_id.clone()),
                        project_workspace_id: Some(workspace_id.clone()),
                        project_workspace_path: Some(root.to_owned()),
                        workspace_kind: Some(workspace.workspace_kind.clone()),
                        remote_connection_id: connection.map(str::to_owned),
                        remote_ssh_host: ssh_host.map(str::to_owned),
                        model_id: source.model_id.clone(),
                        reasoning_preset: source.reasoning_preset.clone(),
                        agent_route_key: source.agent_route_key.clone(),
                        // Explicit Ask, without inheriting a lead's overrides,
                        // execution target, permissions or continuation context.
                        permission_mode: Some(Default::default()),
                        ..SessionConfig::default()
                    },
                    root.to_owned(),
                    Some(creator.clone()),
                )
                .await
                .map_err(adapter)?
        };
        if session.created_by.as_deref() != Some(creator.as_str()) {
            return Err(TeamError::Conflict(
                "member session identity already occupied",
            ));
        }
        self.check_persisted(project, &session, &storage)
            .await
            .map(|_| ())
    }

    fn supports_task(&self, project: &ProjectKey, kind: TaskKind) -> bool {
        self.turns.supports_task(project, kind)
    }

    async fn start(&self, operation_id: &str, execution: &TaskExecution) -> TeamResult<()> {
        self.load(&execution.project, &execution.member.session_id)
            .await?;
        self.turns.start(operation_id, execution).await
    }

    async fn release(
        &self,
        operation_id: &str,
        execution: &TaskExecution,
        cancel: bool,
    ) -> TeamResult<()> {
        self.turns.release(operation_id, execution, cancel).await
    }
}
