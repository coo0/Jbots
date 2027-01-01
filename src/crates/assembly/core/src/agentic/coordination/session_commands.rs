//! Session commands (`/compact`, `/init`, `/reload`) every surface offers.
//!
//! The NSH slash menu and the IM bot router list the same commands from
//! [`crate::agentic::session_policy::session_commands`] and run them here, so a
//! command means the same thing whichever client typed it.
use super::*;
use crate::agentic::session::compression::handoff::is_handoff_turn;
use crate::agentic::session::PromptCacheScope;
use crate::agentic::session_policy::{SessionCommandId, INITIAL_HANDOFF_GENERATION};
use crate::agentic::tools::implementations::skills::SkillRegistry;
use openbitfun_product_domains::context_prune::ContextPruneResult;
use openbitfun_runtime_ports::AgentContextReloadTarget;

/// Refusal code for an idle-only command sent while a turn runs.
pub const SESSION_COMMAND_BUSY_CODE: &str = "session_busy";

/// What a session command started or changed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SessionCommandOutcome {
    /// Manual compaction or a JBots handoff was accepted and runs as `turn_id`.
    CompactionStarted {
        turn_id: String,
    },
    Pruned {
        prune: ContextPruneResult,
    },
    /// The AGENTS.md generation turn was submitted as `turn_id`.
    InitStarted {
        turn_id: String,
    },
    /// Skills and/or project instructions were reloaded.
    Reloaded {
        #[serde(skip_serializing)]
        target: AgentContextReloadTarget,
    },
}

impl SessionCommandOutcome {
    pub fn turn_id(&self) -> Option<&str> {
        match self {
            Self::CompactionStarted { turn_id } | Self::InitStarted { turn_id } => Some(turn_id),
            Self::Reloaded { .. } | Self::Pruned { .. } => None,
        }
    }
}

/// The `/reload` argument; anything else reloads both.
pub fn reload_target_of(arg: Option<&str>) -> AgentContextReloadTarget {
    match arg.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("skills") => AgentContextReloadTarget::Skills,
        Some("instructions") => AgentContextReloadTarget::Instructions,
        _ => AgentContextReloadTarget::All,
    }
}

/// Refreshes user-visible declarative context for a loaded session. Skill
/// discovery and prompt caching keep their owners; this only coordinates.
pub(crate) async fn reload_loaded_session_context(
    session_manager: &SessionManager,
    session_id: &str,
    target: AgentContextReloadTarget,
) -> OpenBitFunResult<()> {
    if session_manager.get_session(session_id).is_none() {
        return Err(OpenBitFunError::NotFound(format!(
            "Session '{session_id}' is not loaded"
        )));
    }
    if target.includes_skills() {
        SkillRegistry::global().refresh().await;
    }
    if target.includes_instructions() {
        session_manager
            .invalidate_prompt_cache(
                session_id,
                PromptCacheScope::UserContext,
                "user_requested_instruction_reload",
            )
            .await;
    }
    Ok(())
}

impl DialogScheduler {
    /// Stable turn ids are also the segment cursor. Read only candidate receipts,
    /// never the entire transcript (the common pre-handoff path needs no disk IO).
    async fn handoff_receipt(
        &self,
        session_id: &str,
        index: usize,
        id: &str,
    ) -> OpenBitFunResult<crate::service::session::DialogTurnData> {
        let path = self
            .session_manager
            .effective_session_storage_path(session_id)
            .await
            .ok_or_else(|| OpenBitFunError::validation("Missing handoff storage"))?;
        self.session_manager
            .persistence_manager()
            .load_dialog_turn(&path, session_id, index)
            .await?
            .filter(|turn| turn.turn_id == id)
            .ok_or_else(|| OpenBitFunError::validation("Missing handoff receipt; refresh session"))
    }

    pub async fn handoff_generation(&self, session_id: &str) -> OpenBitFunResult<String> {
        use crate::service::session::TurnStatus;
        self.coordinator
            .restore_unloaded_session_for_admission(session_id)
            .await?;
        let session = self
            .session_manager
            .get_session(session_id)
            .ok_or_else(|| OpenBitFunError::NotFound("Missing session".into()))?;
        for (index, id) in session.dialog_turn_ids.iter().enumerate().rev() {
            if !id.starts_with("jbots_handoff_") {
                continue;
            }
            let turn = self.handoff_receipt(session_id, index, id).await?;
            if is_handoff_turn(&turn) && turn.status == TurnStatus::Completed {
                return Ok(id.clone());
            }
        }
        Ok(INITIAL_HANDOFF_GENERATION.into())
    }

    pub async fn execute_handoff_command(
        &self,
        session_id: &str,
        arg: Option<&str>,
        request_id: Option<&str>,
        expected_generation: Option<&str>,
    ) -> OpenBitFunResult<SessionCommandOutcome> {
        use crate::service::session::TurnStatus;
        if !SessionCommandId::Handoff.is_enabled() {
            return Err(OpenBitFunError::validation(
                "unknown_session_command: handoff",
            ));
        }
        openbitfun_core_types::validate_session_id(session_id)
            .map_err(OpenBitFunError::Validation)?;
        let request_id = request_id
            .filter(|id| {
                (1..=80).contains(&id.len())
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
            .ok_or_else(|| OpenBitFunError::validation("Invalid handoff request id"))?;
        let focus = arg.unwrap_or_default().trim();
        let turn_id = format!("jbots_handoff_{request_id}");
        let operation = self.lock_session_operation(session_id).await;
        let generation = self.handoff_generation(session_id).await?;
        let session = self
            .session_manager
            .get_session(session_id)
            .ok_or_else(|| OpenBitFunError::NotFound("Missing session".into()))?;
        // A lost response may be retried even after a later segment has started.
        if let Some(index) = session.dialog_turn_ids.iter().position(|id| id == &turn_id) {
            let turn = self.handoff_receipt(session_id, index, &turn_id).await?;
            if !is_handoff_turn(&turn)
                || turn.user_message.content != format!("/handoff {focus}").trim_end()
            {
                return Err(OpenBitFunError::validation(
                    "Handoff request id already used",
                ));
            }
            if !matches!(turn.status, TurnStatus::Completed | TurnStatus::InProgress) {
                return Err(OpenBitFunError::validation(
                    "handoff_failed: previous attempt failed or was cancelled",
                ));
            }
            return Ok(SessionCommandOutcome::CompactionStarted { turn_id });
        }
        if expected_generation != Some(generation.as_str()) {
            return Err(OpenBitFunError::validation(
                "handoff_generation_changed: refresh session before retrying",
            ));
        }
        if self.is_session_busy_or_queued(session_id) {
            return Err(OpenBitFunError::validation(
                "session_busy: /handoff requires an idle session",
            ));
        }
        // Do not drop the admitted operation on a transport disconnect.
        let coordinator = self.coordinator.clone();
        let session_id = session_id.to_owned();
        let focus = focus.to_owned();
        let turn_id = tokio::spawn(async move {
            let _operation = operation;
            coordinator
                .start_handoff_detached(session_id, focus, turn_id)
                .await
        })
        .await
        .map_err(|error| OpenBitFunError::Service(error.to_string()))??;
        Ok(SessionCommandOutcome::CompactionStarted { turn_id })
    }

    pub async fn prune_session(
        &self,
        session_id: &str,
        keep: usize,
    ) -> OpenBitFunResult<ContextPruneResult> {
        let operation = self.lock_session_operation(session_id).await;
        self.coordinator
            .restore_unloaded_session_for_admission(session_id)
            .await?;
        if self.is_session_busy_or_queued(session_id) {
            return Err(OpenBitFunError::validation(
                "session_busy: /prune requires an idle session",
            ));
        }
        let coordinator = self.coordinator.clone();
        let session_id = session_id.to_owned();
        // A dropped remote request must not cancel the disk/cache commit halfway through.
        tokio::spawn(async move {
            let _operation = operation;
            coordinator.prune_context(&session_id, keep).await
        })
        .await
        .map_err(|error| OpenBitFunError::Service(error.to_string()))?
    }

    /// Runs one session command for any surface. The session is restored first
    /// when it is not loaded; idle-only commands are refused with a stable code
    /// while a turn runs or messages wait, instead of racing the running turn.
    pub async fn execute_session_command(
        &self,
        session_id: &str,
        command: SessionCommandId,
        arg: Option<&str>,
        source: DialogTriggerSource,
    ) -> OpenBitFunResult<SessionCommandOutcome> {
        if !command.is_enabled() {
            return Err(OpenBitFunError::validation(format!(
                "unknown_session_command: {}",
                command.as_str()
            )));
        }
        let session_id = session_id.trim();
        openbitfun_core_types::validate_session_id(session_id)
            .map_err(|message| OpenBitFunError::Validation(message.to_string()))?;
        self.coordinator
            .restore_unloaded_session_for_admission(session_id)
            .await?;
        if command.idle_only() && self.is_session_busy_or_queued(session_id) {
            return Err(OpenBitFunError::Validation(format!(
                "{SESSION_COMMAND_BUSY_CODE}: /{} waits until the running turn finishes",
                command.as_str()
            )));
        }
        match command {
            SessionCommandId::Compact => {
                let turn_id = self
                    .coordinator
                    .start_manual_compaction_detached(session_id.to_string(), None)
                    .await?;
                Ok(SessionCommandOutcome::CompactionStarted { turn_id })
            }
            SessionCommandId::Handoff => {
                // Legacy callers have no observed generation. They may only
                // start the first handoff, not silently adopt a newer segment.
                let request_id = uuid::Uuid::new_v4().to_string();
                self.execute_handoff_command(
                    session_id,
                    arg,
                    Some(&request_id),
                    Some(INITIAL_HANDOFF_GENERATION),
                )
                .await
            }
            SessionCommandId::Prune => {
                let keep = crate::agentic::session_policy::prune_turn_count(arg)
                    .map_err(|error| OpenBitFunError::validation(error))?;
                self.prune_session(session_id, keep)
                    .await
                    .map(|prune| SessionCommandOutcome::Pruned { prune })
            }
            SessionCommandId::Init => {
                // The loaded session's own binding locates the workspace.
                let outcome = self
                    .submit_init_agents_md(
                        session_id.to_string(),
                        None,
                        None,
                        None,
                        DialogSubmissionPolicy::for_source(source),
                    )
                    .await
                    .map_err(OpenBitFunError::Service)?;
                let turn_id = match outcome {
                    DialogSubmitOutcome::Started { turn_id, .. }
                    | DialogSubmitOutcome::Queued { turn_id, .. } => turn_id,
                };
                Ok(SessionCommandOutcome::InitStarted { turn_id })
            }
            SessionCommandId::Reload => {
                let target = reload_target_of(arg);
                reload_loaded_session_context(&self.session_manager, session_id, target).await?;
                Ok(SessionCommandOutcome::Reloaded { target })
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/session_commands.rs"]
mod handoff_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_argument_selects_the_target() {
        assert_eq!(reload_target_of(None), AgentContextReloadTarget::All);
        assert_eq!(
            reload_target_of(Some(" Skills ")),
            AgentContextReloadTarget::Skills
        );
        assert_eq!(
            reload_target_of(Some("instructions")),
            AgentContextReloadTarget::Instructions
        );
        assert_eq!(
            reload_target_of(Some("everything")),
            AgentContextReloadTarget::All
        );
    }

    #[test]
    fn outcome_reports_the_turn_it_started() {
        assert_eq!(
            SessionCommandOutcome::CompactionStarted {
                turn_id: "t1".into()
            }
            .turn_id(),
            Some("t1")
        );
        assert_eq!(
            SessionCommandOutcome::Reloaded {
                target: AgentContextReloadTarget::All
            }
            .turn_id(),
            None
        );
    }
}
