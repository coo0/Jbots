pub(super) use openbitfun_agent_runtime::scheduler::turn_settlement::{
    TurnSettlementRegistration, TurnSettlementTracker, TurnSettlementWait,
};

use crate::agentic::jbots_team::{TaskExecution, TeamError, TeamHost, TeamResult};
use crate::agentic::tools::workspace_paths::TeamWorkspace;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
};

pub(crate) const TEAM_TURN_PREFIX: &str = "jbots_team_";
pub(crate) const TEAM_TURN_RECEIPT: &str = "jbotsTeamTurnReceipt";

/// The native executor and pipeline share this host-issued capability, never
/// the caller's turn metadata. Session IDs colliding in-process fail closed.
pub(crate) struct TeamTurnScope {
    pub host: Weak<TeamHost>,
    pub execution: TaskExecution,
    pub workspace: Arc<TeamWorkspace>,
}

fn scopes() -> &'static Mutex<HashMap<String, Arc<TeamTurnScope>>> {
    static SCOPES: OnceLock<Mutex<HashMap<String, Arc<TeamTurnScope>>>> = OnceLock::new();
    SCOPES.get_or_init(Mutex::default)
}

pub(crate) fn team_turn_scope(session: &str) -> Option<Arc<TeamTurnScope>> {
    scopes()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(session)
        .cloned()
}

impl TeamTurnScope {
    pub(crate) fn register(self: &Arc<Self>) -> TeamResult<()> {
        let mut scopes = scopes()
            .lock()
            .map_err(|_| TeamError::Unavailable("team turn fence"))?;
        let session = &self.execution.member.session_id;
        if scopes.contains_key(session) {
            return Err(TeamError::Conflict("member already has a fenced turn"));
        }
        scopes.insert(session.clone(), self.clone());
        Ok(())
    }

    pub(crate) fn retire(self: &Arc<Self>) {
        let mut scopes = scopes().lock().unwrap_or_else(|err| err.into_inner());
        let session = &self.execution.member.session_id;
        if scopes
            .get(session)
            .is_some_and(|scope| Arc::ptr_eq(scope, self))
        {
            scopes.remove(session);
        }
    }

    pub(crate) fn authorizes(&self, turn_id: &str) -> bool {
        let run = &self.execution;
        if run.task.turn_id.as_deref() != Some(turn_id) {
            return false;
        }
        self.host.upgrade().is_some_and(|host| {
            host.service()
                .execution(&run.project, &run.member, turn_id)
                .is_ok_and(|current| {
                    current.team_id == run.team_id
                        && current.lead == run.lead
                        && current.task.id == run.task.id
                        && current.task.attempt == run.task.attempt
                        && current.task.spec == run.task.spec
                        && current.task.worktree == run.task.worktree
                })
        })
    }
}
