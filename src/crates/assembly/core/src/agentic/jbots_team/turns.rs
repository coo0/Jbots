use super::*;
use crate::agentic::coordination::scheduler::{TEAM_WAKE_PREFIX, TEAM_WAKE_RECEIPT};
use crate::agentic::{
    coordination::{
        team_turn_scope, ConversationCoordinator, DialogScheduler, TeamTurnScope, TEAM_TURN_PREFIX,
        TEAM_TURN_RECEIPT,
    },
    core::{Session, SessionAgentRouteOwner, SessionKind, SessionState},
};
use crate::service::session::TurnStatus;
use openbitfun_agent_runtime::scheduler::turn_settlement::TurnSettlementWait;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};

const SETTLEMENT_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WakeDelivery {
    Missing,
    Busy,
    Pending,
    Handled,
    Retired,
}

/// Minted only by the mounted Team host. The native queue rechecks it at
/// dequeue, not merely when a result is offered to a busy session.
#[derive(Clone, Debug)]
pub(crate) struct TeamWakeTicket {
    host: Weak<TeamHost>,
    project: ProjectKey,
    lead: RoleBinding,
    batch_id: uuid::Uuid,
}

impl TeamWakeTicket {
    pub(crate) fn turn_id(&self) -> String {
        format!("{TEAM_WAKE_PREFIX}{}", self.batch_id)
    }

    pub(crate) fn receipt(&self) -> Value {
        json!({"batchId": self.batch_id.to_string(), "project": self.project, "lead": self.lead})
    }

    pub(crate) async fn verify(&self, session_id: &str) -> TeamResult<()> {
        let host = self
            .host
            .upgrade()
            .ok_or(TeamError::Unavailable("Team host"))?;
        if session_id != self.lead.session_id {
            return Err(TeamError::Denied("Team wake session mismatch"));
        }
        host.verify_local_session(&self.project, session_id).await?;
        self.verify_lead()
    }

    pub(crate) fn verify_lead(&self) -> TeamResult<()> {
        let host = self
            .host
            .upgrade()
            .ok_or(TeamError::Unavailable("Team host"))?;
        if host.service().active_lead(&self.project)?.as_ref() != Some(&self.lead) {
            return Err(TeamError::Denied("Team wake lead changed"));
        }
        Ok(())
    }
}

fn parse_wake_batch_id(value: &str) -> TeamResult<uuid::Uuid> {
    let id =
        uuid::Uuid::parse_str(value).map_err(|_| TeamError::Invalid("Team wake batch UUID"))?;
    if value != id.hyphenated().to_string() {
        return Err(TeamError::Invalid("canonical Team wake batch UUID"));
    }
    Ok(id)
}

fn resolve_wake_status(settlement: TurnSettlementWait, status: Option<TurnStatus>) -> WakeDelivery {
    match (settlement, status) {
        (TurnSettlementWait::TimedOut, _) => WakeDelivery::Pending,
        (_, Some(TurnStatus::Completed)) => WakeDelivery::Handled,
        // In-progress disk data from a dead runtime is an admission receipt,
        // not permission to run the batch again after a crash.
        (_, Some(_)) | (TurnSettlementWait::Settled, None) => WakeDelivery::Retired,
        (TurnSettlementWait::Unknown, None) => WakeDelivery::Missing,
    }
}

pub(super) struct NativeTurns {
    coordinator: Arc<ConversationCoordinator>,
    scheduler: Arc<DialogScheduler>,
}

impl NativeTurns {
    pub(super) fn new(
        coordinator: Arc<ConversationCoordinator>,
        scheduler: Arc<DialogScheduler>,
    ) -> Self {
        Self {
            coordinator,
            scheduler,
        }
    }

    fn host(&self) -> TeamResult<Arc<TeamHost>> {
        team_host_on(&self.coordinator, &self.scheduler)
    }

    fn wake_ticket(
        &self,
        project: &ProjectKey,
        lead: &RoleBinding,
        batch_id: &str,
    ) -> TeamResult<TeamWakeTicket> {
        Ok(TeamWakeTicket {
            host: Arc::downgrade(&self.host()?),
            project: project.clone(),
            lead: lead.clone(),
            batch_id: parse_wake_batch_id(batch_id)?,
        })
    }

    async fn wake_storage(&self, ticket: &TeamWakeTicket) -> TeamResult<PathBuf> {
        let session = &ticket.lead.session_id;
        self.host()?
            .verify_local_session(&ticket.project, session)
            .await?;
        let manager = self.coordinator.get_session_manager();
        if manager.get_session_state(session).is_some() {
            return manager
                .require_session_storage_path(session)
                .await
                .map_err(adapter);
        }
        self.coordinator
            .session_storage_for_reference(
                Some(&ticket.project.canonical_workspace_id),
                "",
                None,
                None,
            )
            .await
            .map_err(adapter)
    }

    /// Offer only a new host-issued batch. This path does not discover or
    /// resume tasks and never converts a native terminal receipt into a send.
    pub(super) async fn deliver_wake(
        &self,
        project: &ProjectKey,
        lead: &RoleBinding,
        batch_id: &str,
        notification: &str,
    ) -> TeamResult<WakeDelivery> {
        if notification.trim().is_empty() {
            return Err(TeamError::Invalid("Team wake notification"));
        }
        let ticket = self.wake_ticket(project, lead, batch_id)?;
        let storage = self.wake_storage(&ticket).await?;
        let session_id = &lead.session_id;
        let _guard = self.scheduler.lock_team_admission(session_id).await;
        let status = self.wake_status_locked(&ticket, &storage).await?;
        if status != WakeDelivery::Missing {
            return Ok(status);
        }
        ticket.verify(session_id).await?;
        let manager = self.coordinator.get_session_manager();
        let session = if let Some(session) = manager.get_session(session_id) {
            session
        } else {
            self.coordinator
                .restore_session_from_storage_path(&storage, session_id)
                .await
                .map_err(adapter)?
        };
        if !self
            .scheduler
            .enqueue_team_wake_locked(&session, ticket.clone(), notification)
            .await
            .map_err(adapter)?
        {
            return Ok(WakeDelivery::Busy);
        }
        self.wake_status_locked(&ticket, &storage).await
    }

    pub(super) async fn wake_status(
        &self,
        project: &ProjectKey,
        lead: &RoleBinding,
        batch_id: &str,
    ) -> TeamResult<WakeDelivery> {
        let ticket = self.wake_ticket(project, lead, batch_id)?;
        let storage = self.wake_storage(&ticket).await?;
        let _guard = self.scheduler.lock_team_admission(&lead.session_id).await;
        self.wake_status_locked(&ticket, &storage).await
    }

    async fn wake_status_locked(
        &self,
        ticket: &TeamWakeTicket,
        storage: &Path,
    ) -> TeamResult<WakeDelivery> {
        let session_id = &ticket.lead.session_id;
        let turn_id = ticket.turn_id();
        let settlement = self
            .coordinator
            .observe_team_wake_settlement(session_id, &turn_id, Duration::ZERO)
            .await;
        if settlement == TurnSettlementWait::TimedOut {
            return Ok(WakeDelivery::Pending);
        }
        let manager = self.coordinator.get_session_manager();
        let session = manager
            .read_session_header(Some(storage), session_id, false)
            .await
            .map_err(adapter)?;
        let persistence = manager.persistence_manager();
        let index = session.dialog_turn_ids.iter().position(|id| id == &turn_id);
        let expected = ticket.receipt();
        let candidates = if let Some(index) = index {
            index..=index
        } else {
            // A crash can leave a turn on disk beyond the session header.
            // A cancelled queued wake, by contrast, has no turn on disk.
            let Some(last) = persistence
                .max_stored_turn_index(storage, session_id)
                .await
                .map_err(adapter)?
            else {
                return Ok(resolve_wake_status(settlement, None));
            };
            session.dialog_turn_ids.len()..=last
        };
        for candidate in candidates {
            let record = persistence
                .load_dialog_turn(storage, session_id, candidate)
                .await
                .map_err(adapter)?
                .ok_or(TeamError::Conflict("Team wake history is incomplete"))?;
            if record.turn_id == turn_id {
                if record.session_id != *session_id
                    || record
                        .user_message
                        .metadata
                        .as_ref()
                        .and_then(|metadata| metadata.get(TEAM_WAKE_RECEIPT))
                        != Some(&expected)
                {
                    return Err(TeamError::Conflict(
                        "Team wake receipt does not match the batch",
                    ));
                }
                return Ok(resolve_wake_status(settlement, Some(record.status)));
            }
        }
        if index.is_some() {
            return Err(TeamError::Conflict(
                "Team wake admission receipt is missing",
            ));
        }
        Ok(resolve_wake_status(settlement, None))
    }

    async fn project_root(&self, project: &ProjectKey, session: &Session) -> TeamResult<PathBuf> {
        if project.owner_runtime_id.trim().is_empty()
            || session.kind != SessionKind::Standard
            || session.config.agent_route_owner != SessionAgentRouteOwner::Local
            || session.config.is_remote_workspace()
            || !ordinary_local_target(session.config.execution_target.as_ref())
            || crate::agentic::session_policy::is_acp_mode_id(&session.agent_type)
            || crate::agentic::session_policy::is_assistant_mode_id(&session.agent_type)
        {
            return Err(TeamError::Denied("local native project session required"));
        }
        let manager = self.coordinator.get_session_manager();
        let binding = manager
            .build_workspace_binding(&session.config)
            .await
            .ok_or(TeamError::Denied("canonical workspace binding required"))?;
        if binding.is_remote()
            || binding.project_workspace_id.as_deref()
                != Some(project.canonical_workspace_id.as_str())
        {
            return Err(TeamError::Unavailable(
                "Team execution requires an owned local workspace",
            ));
        }
        let workspace = super::bootstrap::owned_local_workspace(
            &self.coordinator,
            &project.canonical_workspace_id,
        )
        .await?;
        if workspace.project_workspace_id().map_err(adapter)? != project.canonical_workspace_id {
            return Err(TeamError::Denied("canonical local project required"));
        }
        let root = tokio::fs::canonicalize(&workspace.root_path)
            .await
            .map_err(adapter)?;
        if !root.is_dir()
            || tokio::fs::canonicalize(&binding.project_root_path)
                .await
                .map_err(adapter)?
                != root
            || tokio::fs::canonicalize(&binding.root_path)
                .await
                .map_err(adapter)?
                != root
        {
            return Err(TeamError::Denied(
                "session project or execution root changed",
            ));
        }
        if let Some(target) = &session.config.execution_target {
            if tokio::fs::canonicalize(&target.root_path)
                .await
                .map_err(adapter)?
                != root
            {
                return Err(TeamError::Denied("session execution target root changed"));
            }
        }
        Ok(root)
    }

    /// Read the scheduler's durable admission record, not a user-visible
    /// event, in-memory queue observation or the product effect's intent.
    async fn persisted(&self, run: &TaskExecution, turn: &str) -> TeamResult<bool> {
        let manager = self.coordinator.get_session_manager();
        let session = manager
            .get_session(&run.member.session_id)
            .ok_or(TeamError::NotFound("member session"))?;
        let storage = manager
            .require_session_storage_path(&session.session_id)
            .await
            .map_err(adapter)?;
        let persistence = manager.persistence_manager();
        // Include a file written just before a crash, even if session metadata
        // or its in-memory projection had not yet advanced to the new index.
        let Some(last) = persistence
            .max_stored_turn_index(&storage, &session.session_id)
            .await
            .map_err(adapter)?
        else {
            return if session.dialog_turn_ids.iter().any(|id| id == turn) {
                Err(TeamError::Conflict("Team turn receipt is missing"))
            } else {
                Ok(false)
            };
        };
        let indices = session
            .dialog_turn_ids
            .iter()
            .position(|id| id == turn)
            .map_or_else(
                || (session.dialog_turn_ids.len()..=last).collect::<Vec<_>>(),
                |i| vec![i],
            );
        for index in indices {
            let record = persistence
                .load_dialog_turn(&storage, &session.session_id, index)
                .await
                .map_err(adapter)?
                .ok_or(TeamError::Conflict("Team turn history is incomplete"))?;
            if record.turn_id == turn {
                if record.session_id != session.session_id
                    || !record
                        .user_message
                        .metadata
                        .as_ref()
                        .and_then(|metadata| metadata.get(TEAM_TURN_RECEIPT))
                        .is_some_and(|actual| matching_receipt(actual, run))
                {
                    return Err(TeamError::Conflict(
                        "Team turn receipt does not match the attempt",
                    ));
                }
                return Ok(true);
            }
        }
        if session.dialog_turn_ids.iter().any(|id| id == turn) {
            return Err(TeamError::Conflict("Team turn receipt is missing"));
        }
        Ok(false)
    }

    async fn quiescent(&self, run: &TaskExecution, turn: &str) -> TeamResult<()> {
        let session = &run.member.session_id;
        self.coordinator
            .wait_for_turn_settlement(session, turn, SETTLEMENT_WAIT)
            .await
            .map_err(adapter)?;
        let _guard = self.scheduler.lock_team_admission(session).await;
        if !self.scheduler.team_session_quiescent(session) {
            return Err(TeamError::Conflict("Team turn is still draining"));
        }
        if !self.persisted(run, turn).await? {
            return Err(TeamError::Conflict(
                "Team turn receipt is missing after settlement",
            ));
        }
        Ok(())
    }

    fn watch(&self, scope: Arc<TeamTurnScope>, turn: String) {
        let native = Self::new(self.coordinator.clone(), self.scheduler.clone());
        tokio::spawn(async move {
            let run = &scope.execution;
            loop {
                if !team_turn_scope(&run.member.session_id)
                    .is_some_and(|active| Arc::ptr_eq(&active, &scope))
                {
                    return;
                }
                let Some(host) = scope.host.upgrade() else {
                    return;
                };
                match native.quiescent(run, &turn).await {
                    Ok(()) => {
                        match host.service().settle_unreported(
                            &run.project,
                            &run.member,
                            &turn,
                            "Member turn ended without a structured Team report.",
                        ) {
                            Ok(_) => {
                                scope.retire();
                                return;
                            }
                            Err(error) => log::warn!("Unable to settle Team turn: {error}"),
                        }
                    }
                    Err(error) => log::debug!("Team turn has not settled: {error}"),
                }
                drop(host);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
}

fn ordinary_local_target(target: Option<&openbitfun_core_types::SessionExecutionTarget>) -> bool {
    target.is_none_or(|target| {
        *target == openbitfun_core_types::SessionExecutionTarget::local(target.root_path.as_str())
    })
}

#[cfg(test)]
#[test]
fn ordinary_local_target_does_not_admit_worktree_identity() {
    use openbitfun_core_types::{SessionExecutionTarget, SessionExecutionTargetKind};

    let mut target = SessionExecutionTarget::local("/project");
    assert!(ordinary_local_target(None));
    assert!(ordinary_local_target(Some(&target)));
    target.kind = SessionExecutionTargetKind::ManagedWorktree;
    assert!(!ordinary_local_target(Some(&target)));
    target.kind = SessionExecutionTargetKind::Local;
    target.worktree_id = Some("tree".into());
    assert!(!ordinary_local_target(Some(&target)));
}

fn adapter(error: impl std::fmt::Display) -> TeamError {
    TeamError::Adapter(error.to_string())
}

fn operation(run: &TaskExecution, state: TaskState) -> String {
    format!(
        "{}:{}:{}:{state:?}",
        run.team_id, run.task.id, run.task.attempt
    )
}

fn receipt(run: &TaskExecution) -> Value {
    use sha2::{Digest, Sha256};
    let mut value = json!({"operationId": operation(run, TaskState::Starting), "project": run.project,
        "member": run.member, "lead": run.lead, "kind": run.task.spec.kind,
        "worktree": run.task.worktree});
    // Release sees the newly submitted delivery too. Bind the receipt to the
    // preceding rejected version, not whichever delivery happens to be last.
    if let Some((delivery, source, message)) = revision(&run.task) {
        value["revision"] = json!({"version":delivery.version,"source":source,
            "digest":hex::encode(Sha256::digest(message.as_bytes()))});
    }
    value
}

fn matching_receipt(actual: &Value, run: &TaskExecution) -> bool {
    let mut expected = receipt(run);
    if actual.get("revision").is_none() {
        // Old admissions predate feedback receipts. Recognize the admission so
        // recovery never replays it, without inventing proof of feedback.
        if let Value::Object(fields) = &mut expected {
            fields.remove("revision");
        }
    }
    actual == &expected
}

fn turn_id(run: &TaskExecution) -> TeamResult<&str> {
    let turn = run
        .task
        .turn_id
        .as_deref()
        .ok_or(TeamError::Invalid("Team turn ID"))?;
    if run.task.attempt == 0
        || turn != format!("{TEAM_TURN_PREFIX}{}_{}", run.task.id, run.task.attempt)
    {
        return Err(TeamError::Invalid("Team attempt identity"));
    }
    Ok(turn)
}

#[async_trait]
impl TeamTurnPort for NativeTurns {
    async fn verify_project(&self, project: &ProjectKey, session: &Session) -> TeamResult<()> {
        self.project_root(project, session).await.map(|_| ())
    }

    #[cfg(feature = "git")]
    async fn prepare_project(&self, project: &ProjectKey) {
        if project.repo_identity == NON_GIT_PROJECT {
            return;
        }
        let result = async {
            let host = self.host()?;
            let workspace = super::bootstrap::owned_local_workspace(
                &self.coordinator,
                &project.canonical_workspace_id,
            )
            .await?;
            host.git()?
                .register_local_checkout(project.clone(), &workspace.root_path)
                .await
        }
        .await;
        if let Err(error) = result {
            log::debug!("Team code checkout unavailable: {error}");
        }
    }

    fn supports_task(&self, project: &ProjectKey, kind: TaskKind) -> bool {
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return false;
        }
        if kind == TaskKind::Analysis {
            return true;
        }
        #[cfg(feature = "git")]
        return self
            .host()
            .is_ok_and(|host| host.git().is_ok_and(|git| git.supports(project)));
        #[cfg(not(feature = "git"))]
        {
            let _ = project;
            false
        }
    }

    async fn start(&self, operation_id: &str, run: &TaskExecution) -> TeamResult<()> {
        let turn = turn_id(run)?;
        if run.task.state != TaskState::Starting
            || operation_id != operation(run, TaskState::Starting)
        {
            return Err(TeamError::Denied(
                "Team start operation does not match the ticket",
            ));
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        {
            let _ = turn;
            return Err(TeamError::Unavailable("isolated Team tool filesystem"));
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let native = Self::new(self.coordinator.clone(), self.scheduler.clone());
            let run = run.clone();
            // Do not drop the admission future after reserving the fence if a
            // controller or worker is disconnected mid-start.
            tokio::spawn(async move { native.start_owned(run).await })
                .await
                .map_err(adapter)?
        }
    }

    async fn recover_running(&self, run: &TaskExecution) -> TeamResult<RunningTurnRecovery> {
        if run.task.state != TaskState::Running {
            return Err(TeamError::Invalid("running Team ticket required"));
        }
        let turn = turn_id(run)?;
        let session = &run.member.session_id;
        let _guard = self.scheduler.lock_team_admission(session).await;
        if !self.persisted(run, turn).await? {
            return Err(TeamError::Conflict(
                "Running Team turn has no durable receipt",
            ));
        }
        if self.scheduler.team_turn_active(session, turn) {
            return if team_turn_scope(session).is_some_and(|scope| scope.authorizes(turn)) {
                Ok(RunningTurnRecovery::Live)
            } else {
                Err(TeamError::Conflict(
                    "live Team turn has no matching execution fence",
                ))
            };
        }
        if !self.scheduler.team_session_quiescent(session) {
            return Err(TeamError::Conflict("Team turn recovery is not quiescent"));
        }
        Ok(RunningTurnRecovery::Interrupted)
    }

    async fn release(
        &self,
        operation_id: &str,
        run: &TaskExecution,
        cancel: bool,
    ) -> TeamResult<()> {
        let state = if cancel {
            TaskState::Cancelling
        } else {
            TaskState::Releasing
        };
        if run.task.state != state || operation_id != operation(run, state) {
            return Err(TeamError::Denied(
                "Team release operation does not match the ticket",
            ));
        }
        let turn = turn_id(run)?;
        let session = &run.member.session_id;
        let (scope, live) = {
            let _guard = self.scheduler.lock_team_admission(session).await;
            let scope = team_turn_scope(session);
            if scope.as_ref().is_some_and(|entry| {
                receipt(&entry.execution) != receipt(run)
                    || entry.execution.task.turn_id.as_deref() != Some(turn)
            }) {
                return Err(TeamError::Conflict(
                    "a different Team attempt owns this session",
                ));
            }
            let live = self.scheduler.team_turn_active(session, turn);
            if !live && self.scheduler.team_session_quiescent(session) && scope.is_none() {
                if self.persisted(run, turn).await? || cancel {
                    return Ok(());
                }
                return Err(TeamError::Conflict("Team report has no admitted turn"));
            }
            (scope, live)
        };
        if live && cancel {
            // If normal settlement wins the race, the wait below still proves
            // quiescence. Never cancel whichever newer turn happens to be active.
            if let Err(error) = self.scheduler.cancel_team_turn(session, turn).await {
                log::debug!("Exact Team cancellation raced settlement: {error}");
            }
        }
        self.quiescent(run, turn).await?;
        if let Some(scope) = scope {
            scope.retire();
        }
        Ok(())
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl NativeTurns {
    async fn start_owned(&self, run: TaskExecution) -> TeamResult<()> {
        use crate::agentic::tools::workspace_paths::TeamWorkspace;
        let host = self.host()?;
        let turn = turn_id(&run)?.to_owned();
        let session_id = &run.member.session_id;
        let _guard = self.scheduler.lock_team_admission(session_id).await;
        let current = host.service().execution(&run.project, &run.member, &turn)?;
        if current != run {
            return Err(TeamError::Conflict("Team start ticket changed"));
        }
        if self.persisted(&run, &turn).await? {
            if self.scheduler.team_turn_active(session_id, &turn) {
                return if team_turn_scope(session_id).is_some_and(|scope| scope.authorizes(&turn)) {
                    Ok(())
                } else {
                    Err(TeamError::Conflict(
                        "live Team turn has no matching execution fence",
                    ))
                };
            }
            if !self.scheduler.team_session_quiescent(session_id) {
                return Err(TeamError::Conflict("Team turn is still draining"));
            }
            host.service().settle_unreported(
                &run.project,
                &run.member,
                &turn,
                "Previously admitted member turn ended without a structured Team report.",
            )?;
            if let Some(scope) = team_turn_scope(session_id)
                .filter(|scope| scope.execution.task.turn_id.as_deref() == Some(turn.as_str()))
            {
                scope.retire();
            }
            return Ok(());
        }
        if !self.scheduler.can_evict_session(session_id) {
            return Err(TeamError::Conflict(
                "member must be idle without queued work",
            ));
        }
        let manager = self.coordinator.get_session_manager();
        let session = manager
            .get_session(session_id)
            .ok_or(TeamError::NotFound("member session"))?;
        if !matches!(session.state, SessionState::Idle)
            || !session.config.enable_tools
            || manager.is_transient_session(session_id)
        {
            return Err(TeamError::Denied(
                "idle persisted native member with tools required",
            ));
        }
        // DeepResearch completion can write through the coordinator's ordinary
        // workspace provider, outside the Team tool pipeline.
        #[cfg(feature = "deep-research")]
        if openbitfun_agent_workflows::deep_research::should_post_process_research_report(
            openbitfun_core_types::agent_identity::canonical_agent_id(session.agent_type.trim()),
            true,
        ) {
            return Err(TeamError::Unavailable(
                "DeepResearch report post-processing in Team turns",
            ));
        }
        self.scheduler
            .verify_team_session_ready(&session)
            .await
            .map_err(adapter)?;
        let prepared: TeamResult<_> = async {
            let project_root = self.project_root(&run.project, &session).await?;
            let mut prompt = assignment_message(&run.task)?;
            let view = host.service().team_by_id(&run.project, &run.team_id)?;
            let member = run.task.spec.member_id.clone();
            let directory = project_root.clone();
            let references = tokio::task::spawn_blocking(move || {
                super::documents::context(&directory, &view, Some(&member))
            })
            .await
            .map_err(adapter)??;
            if !references.is_empty() {
                prompt.push_str("\n\n");
                prompt.push_str(&references);
            }
            if !run.task.spec.dependencies.is_empty() {
                let mut inputs = run.clone();
                for dep in &mut inputs.task.spec.dependencies {
                    if let Some((id, _)) = dep.split_once('@') {
                        *dep = id.to_owned();
                    }
                }
                prompt.push_str(&super::inspection::dependencies(&inputs).await?);
                // A concurrent rejection invalidates this read before admission.
                host.service().execution(&run.project, &run.member, &turn)?;
            }
            let (root, writes) = match run.task.spec.kind {
                TaskKind::Analysis => (project_root, Vec::new()),
                #[cfg(not(feature = "git"))]
                TaskKind::Code => return Err(TeamError::Unavailable("Team Git runtime")),
                #[cfg(feature = "git")]
                TaskKind::Code => {
                    let git = host.git()?;
                    git.register_local_checkout(run.project.clone(), &project_root)
                        .await?;
                    let root = git.execution_path(&run).await?;
                    if root.starts_with(&project_root)
                        || project_root.starts_with(&root)
                        || run.task.spec.scope.is_empty()
                    {
                        return Err(TeamError::Denied(
                            "separate managed Team worktree and explicit write scope required",
                        ));
                    }
                    (
                        root,
                        run.task.spec.scope.iter().map(PathBuf::from).collect(),
                    )
                }
            };
            let workspace = Arc::new(TeamWorkspace::open(root, writes).map_err(adapter)?);
            Ok((prompt, workspace))
        }
        .await;
        let (prompt, workspace) = match prepared {
            Ok(result) => result,
            Err(error) => return host.service().block_unadmitted(&run, &error),
        };
        let durable_receipt = receipt(&run);
        let scope = Arc::new(TeamTurnScope {
            host: Arc::downgrade(&host),
            execution: run.clone(),
            workspace,
        });
        scope.register()?;
        let result = self
            .scheduler
            .start_team_turn_locked(&scope, &session, &turn, prompt, durable_receipt)
            .await;
        match (self.persisted(&run, &turn).await?, result) {
            (true, result) => {
                self.watch(scope, turn);
                result.map_err(adapter)
            }
            (false, Err(error)) if self.scheduler.team_session_quiescent(session_id) => {
                scope.retire();
                host.service().block_unadmitted(&run, &adapter(error))
            }
            // An uncertain admission is deliberately fenced. Never retry it
            // as an ordinary send or allow an unfenced tool execution.
            (false, _) => Err(TeamError::Conflict("Team admission lacks durable evidence")),
        }
    }
}

fn revision(task: &TeamTask) -> Option<(&Delivery, &'static str, &str)> {
    let delivery = task
        .deliveries
        .iter()
        .rev()
        .find(|d| d.attempt < task.attempt)?;
    let (source, message) = if let Some(feedback) = delivery.feedback.as_deref() {
        ("user", feedback)
    } else {
        (
            "lead",
            delivery
                .review
                .as_ref()
                .filter(|r| !r.passed)?
                .note
                .as_str(),
        )
    };
    Some((delivery, source, message))
}

fn revision_text(task: &TeamTask) -> Option<String> {
    let (delivery, source, note) = revision(task)?;
    if note.trim().is_empty() {
        return None;
    }
    let source = if source == "user" { "用户" } else { "主管" };
    Some(format!("{source}退回 v{} · 第 {} 次执行\n{}\n\n在已授权范围内按最新有效意见修订原成果；原验收条款仅在不冲突时保留。权限不变，要求矛盾或超出范围时报告阻塞。交付时说明改动和验证结果。", delivery.version, task.attempt, note))
}

pub(super) fn assignment_message(task: &TeamTask) -> TeamResult<String> {
    let mut text = task_message(&task.spec);
    if !task.deliveries.is_empty() {
        if task.deliveries.last().is_some_and(|d| {
            d.attempt >= task.attempt
                || d.version != task.deliveries.len() as u64
                || d.approval.is_some()
        }) {
            return Err(TeamError::Invalid("rework delivery attempt mismatch"));
        }
        let feedback = revision_text(task).ok_or(TeamError::Invalid("missing rework feedback"))?;
        text.push_str("\n\n");
        text.push_str(&feedback);
    }
    Ok(text)
}

pub(crate) fn assignment_card(task: &TeamTask) -> Value {
    let mut card = task_card(&task.spec);
    if let Some(text) = revision_text(task) {
        card["objective"] = json!(format!("{}\n\n{}", task.spec.objective, text));
        card["attempt"] = json!(task.attempt);
        if let Some((d, source, note)) = revision(task) {
            card["revision"] = json!({"version":d.version, "source":source, "feedback":note});
        }
    }
    card
}

fn task_message(spec: &TaskSpec) -> String {
    let mut text = format!("**{}**\n\n{}", spec.request_ref, spec.objective);
    if !spec.scope.is_empty() {
        text.push_str(&format!("\n\n范围：{}", spec.scope.join("、")));
    }
    if !spec.checks.is_empty() {
        text.push_str("\n\n验收要求：\n- ");
        text.push_str(&spec.checks.join("\n- "));
    }
    text
}

pub(crate) fn task_card(spec: &TaskSpec) -> serde_json::Value {
    serde_json::json!({
        "title": spec.request_ref,
        "objective": spec.objective,
        "kind": spec.kind,
        "scope": spec.scope,
        "checks": spec.checks,
    })
}

#[test]
fn team_wake_status_never_replays_a_persisted_admission() {
    use TurnSettlementWait::{Settled, TimedOut, Unknown};
    assert_eq!(resolve_wake_status(TimedOut, None), WakeDelivery::Pending);
    assert_eq!(resolve_wake_status(Settled, None), WakeDelivery::Retired);
    assert_eq!(resolve_wake_status(Unknown, None), WakeDelivery::Missing);
    assert_eq!(
        resolve_wake_status(Unknown, Some(TurnStatus::Completed)),
        WakeDelivery::Handled
    );
    for status in [
        TurnStatus::Cancelled,
        TurnStatus::Error,
        TurnStatus::InProgress,
    ] {
        assert_eq!(
            resolve_wake_status(Unknown, Some(status)),
            WakeDelivery::Retired
        );
    }
}

#[test]
fn team_wake_uses_only_canonical_batch_identity() {
    let batch = "fedcba98-7654-3210-ffff-0123456789ab";
    assert_eq!(parse_wake_batch_id(batch).unwrap().to_string(), batch);
    assert!(parse_wake_batch_id(&batch.to_ascii_uppercase()).is_err());
    assert!(parse_wake_batch_id("old-attempt").is_err());
}

#[test]
fn team_member_message_keeps_protocol_out_of_the_transcript() {
    let spec = TaskSpec {
        member_id: "member-private".into(),
        request_ref: "检查首页".into(),
        objective: "核对布局".into(),
        dependencies: vec![],
        scope: vec!["src".into()],
        checks: vec!["按钮位置".into()],
        kind: TaskKind::Analysis,
    };
    let message = task_message(&spec);
    assert!(message.contains("核对布局") && message.contains("按钮位置"));
    assert!(!message.contains("member-private") && !message.contains("report_team_task"));
    assert_eq!(task_card(&spec)["kind"], "analysis");
    assert_eq!(task_card(&spec)["title"], "检查首页");
}
