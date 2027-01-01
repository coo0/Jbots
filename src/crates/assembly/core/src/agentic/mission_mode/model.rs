use super::invalid;
use crate::agentic::goal_mode::{ThreadGoal, ThreadGoalStatus};
use crate::util::errors::OpenBitFunResult;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionMode {
    #[default]
    Confirm,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionSource {
    pub path: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMissionRequest {
    pub session_id: String,
    pub objective: String,
    #[serde(default)]
    pub sources: Vec<MissionSource>,
    #[serde(default)]
    pub mode: MissionMode,
    pub operation_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetMissionRequest {
    pub session_id: String,
    pub phase_id: Option<String>,
    pub task_id: Option<String>,
    pub known_revision: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionAction {
    Approve,
    Pause,
    Resume,
    Retry,
    ConfirmEvidence,
    Terminate,
    Clear,
    Adjust,
    ApplyPreview,
    DiscardPreview,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlMissionRequest {
    pub session_id: String,
    pub mission_id: String,
    pub expected_revision: u64,
    pub operation_id: String,
    pub action: MissionAction,
    pub check_id: Option<String>,
    pub summary: Option<String>,
    pub plan: Option<MissionPlan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionStep {
    Planning,
    AwaitingApproval,
    ExecuteTask,
    ReviewPhase,
    ReviewFinal,
    Delivered,
    Terminated,
    Cleared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    Review,
    Executable,
    Manual,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionCheck {
    pub id: String,
    pub kind: CheckKind,
    pub acceptance: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionRequirement {
    pub id: String,
    pub source_ref: Option<String>,
    pub locator: String,
    pub text: String,
    pub acceptance: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionTask {
    pub id: String,
    pub title: String,
    pub requirement_ids: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub checks: Vec<MissionCheck>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionPhase {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub tasks: Vec<MissionTask>,
    pub checks: Vec<MissionCheck>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MissionPlan {
    pub requirements: Vec<MissionRequirement>,
    pub phases: Vec<MissionPhase>,
    pub final_checks: Vec<MissionCheck>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionEvidence {
    pub check_id: String,
    pub kind: EvidenceKind,
    pub summary: String,
    pub artifact_ref: Option<String>,
    pub artifact_version: Option<String>,
    pub turn_id: Option<String>,
    pub tool_call_id: Option<String>,
    pub checked_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    ModelReview,
    UserConfirmation,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionPhaseSummary {
    pub id: String,
    pub title: String,
    pub accepted_tasks: usize,
    pub total_tasks: usize,
    pub accepted: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionView {
    pub schema_version: u32,
    pub mission_id: String,
    pub session_id: String,
    pub goal_id: Option<String>,
    pub goal_status: Option<ThreadGoalStatus>,
    pub revision: u64,
    pub plan_version: u64,
    pub mode: MissionMode,
    pub objective: String,
    pub sources: Vec<MissionSource>,
    pub step: MissionStep,
    pub current_phase_id: Option<String>,
    pub current_task_id: Option<String>,
    #[serde(default)]
    pub active_task_ids: Vec<String>,
    pub accepted_tasks: usize,
    pub total_tasks: usize,
    pub accepted_phases: usize,
    pub total_phases: usize,
    pub phases: Vec<MissionPhaseSummary>,
    pub phase: Option<MissionPhase>,
    pub task: Option<MissionTask>,
    pub accepted_task_ids: Vec<String>,
    pub pending_checks: Vec<MissionCheck>,
    pub evidence: Vec<MissionEvidence>,
    pub allowed_actions: Vec<MissionAction>,
    pub blocker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_plan: Option<MissionPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_preview: Option<MissionPlan>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Mission {
    pub schema_version: u32,
    pub mission_id: String,
    pub session_id: String,
    pub goal_id: Option<String>,
    pub revision: u64,
    #[serde(default)]
    pub run_generation: u64,
    pub plan_version: u64,
    pub mode: MissionMode,
    pub objective: String,
    pub sources: Vec<MissionSource>,
    pub create_operation_id: String,
    pub planning_turn_id: String,
    pub step: MissionStep,
    pub plan: Option<MissionPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_preview: Option<MissionPlan>,
    #[serde(default)]
    pub active_task_ids: Vec<String>,
    pub accepted_tasks: HashSet<String>,
    pub accepted_phases: HashSet<String>,
    pub evidence: Vec<MissionEvidence>,
    pub operations: HashMap<String, u64>,
    pub blocker: Option<String>,
    #[serde(default)]
    pub peer_device_control: bool,
    #[serde(default)]
    pub source_digests: HashMap<String, [u8; 32]>,
    #[serde(default)]
    pub final_review_confirmable: bool,
    #[serde(default)]
    pub step_review_confirmable: bool,
}

pub(crate) fn text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.contains('\0')
}

impl MissionPlan {
    pub(crate) fn validate(&self, sources: &[MissionSource]) -> OpenBitFunResult<()> {
        if self.requirements.is_empty()
            || self.requirements.len() > 256
            || self.phases.is_empty()
            || self.phases.len() > 32
            || self.final_checks.is_empty()
            || !self
                .final_checks
                .iter()
                .any(|check| check.kind == CheckKind::Review)
        {
            return Err(invalid(
                "Mission requires requirements, phases, and a final review",
            ));
        }
        let mut ids = HashSet::new();
        let mut add_id = |id: &str| {
            if text(id, 80)
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                && ids.insert(id.to_owned())
            {
                Ok(())
            } else {
                Err(invalid(format!(
                    "Invalid or duplicate Mission node ID: {id}"
                )))
            }
        };
        let mut uncovered: HashSet<&str> =
            self.requirements.iter().map(|r| r.id.as_str()).collect();
        let requirements = uncovered.clone();
        let mut referenced_sources = HashSet::new();
        for requirement in &self.requirements {
            add_id(&requirement.id)?;
            if !text(&requirement.text, 2048)
                || !text(&requirement.locator, 256)
                || !text(&requirement.acceptance, 1024)
            {
                return Err(invalid(
                    "Invalid Mission requirement text, locator or acceptance",
                ));
            }
            if let Some(path) = &requirement.source_ref {
                if !sources.iter().any(|source| &source.path == path) {
                    return Err(invalid("Unknown Mission requirement source"));
                }
                referenced_sources.insert(path.as_str());
            }
        }
        if sources
            .iter()
            .any(|source| !referenced_sources.contains(source.path.as_str()))
        {
            return Err(invalid(
                "Every Mission source must be represented in the requirements",
            ));
        }
        let mut phases = HashSet::new();
        let mut tasks = HashSet::new();
        let mut check_groups = vec![self.final_checks.as_slice()];
        for phase in &self.phases {
            add_id(&phase.id)?;
            if !text(&phase.title, 256)
                || phase.tasks.is_empty()
                || !phase
                    .depends_on
                    .iter()
                    .all(|id| phases.contains(id.as_str()))
            {
                return Err(invalid("Phase dependencies must refer to earlier phases"));
            }
            phases.insert(phase.id.as_str());
            check_groups.push(&phase.checks);
            for task in &phase.tasks {
                add_id(&task.id)?;
                if !text(&task.title, 256)
                    || task.requirement_ids.is_empty()
                    || !task
                        .requirement_ids
                        .iter()
                        .all(|id| requirements.contains(id.as_str()))
                    || !task.depends_on.iter().all(|id| tasks.contains(id.as_str()))
                {
                    return Err(invalid(
                        "Tasks must cover known requirements and depend only on earlier tasks",
                    ));
                }
                for id in &task.requirement_ids {
                    uncovered.remove(id.as_str());
                }
                tasks.insert(task.id.as_str());
                check_groups.push(&task.checks);
            }
        }
        if !uncovered.is_empty() || tasks.len() > 256 {
            return Err(invalid(
                "Mission has uncovered requirements or too many tasks",
            ));
        }
        for checks in check_groups {
            if checks.len() > 16 {
                return Err(invalid(
                    "Each Mission task and review allows at most 16 checks",
                ));
            }
            for check in checks {
                add_id(&check.id)?;
                if !text(&check.acceptance, 1024) {
                    return Err(invalid("Invalid Mission check acceptance"));
                }
            }
        }
        if serde_json::to_vec(self)?.len() > 160 * 1024 {
            return Err(invalid("Mission plan exceeds the durable snapshot budget"));
        }
        Ok(())
    }
}

impl Mission {
    pub(crate) fn matches_run_generation(&self, metadata: &serde_json::Value) -> bool {
        self.run_generation != 0
            && metadata
                .get("threadGoalContinuation")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            && metadata
                .get(super::RUN_GENERATION_KEY)
                .and_then(serde_json::Value::as_u64)
                == Some(self.run_generation)
    }

    pub fn live(&self) -> bool {
        !matches!(
            self.step,
            MissionStep::Delivered | MissionStep::Terminated | MissionStep::Cleared
        )
    }

    pub fn cursor(&self) -> (Option<&MissionPhase>, Option<&MissionTask>) {
        let phase = self.plan.as_ref().and_then(|p| {
            p.phases
                .iter()
                .find(|p| !self.accepted_phases.contains(&p.id))
        });
        let task = phase.and_then(|p| {
            self.active_task_ids
                .first()
                .and_then(|id| p.tasks.iter().find(|t| &t.id == id && self.ready(t)))
                .or_else(|| p.tasks.iter().find(|t| self.ready(t)))
        });
        (phase, task)
    }

    fn ready(&self, task: &MissionTask) -> bool {
        !self.accepted_tasks.contains(&task.id)
            && task
                .depends_on
                .iter()
                .all(|id| self.accepted_tasks.contains(id))
    }

    pub fn start_tasks(&mut self, ids: Vec<String>) -> OpenBitFunResult<()> {
        let (Some(phase), Some(_)) = self.cursor() else {
            return Err(invalid("No current Mission task"));
        };
        let mut seen = HashSet::new();
        if self.step != MissionStep::ExecuteTask
            || self.step_review_confirmable
            || ids.is_empty()
            || ids.len() > phase.tasks.len()
            || !ids.iter().all(|id| {
                seen.insert(id) && phase.tasks.iter().any(|t| &t.id == id && self.ready(t))
            })
        {
            return Err(invalid("Select distinct unfinished tasks in the current phase with all dependencies accepted"));
        }
        self.active_task_ids = ids;
        Ok(())
    }

    pub fn advance(&mut self) {
        let (phase, task) = self.cursor();
        if let (Some(phase), None) = (phase, task) {
            if phase.checks.is_empty()
                && phase
                    .tasks
                    .iter()
                    .all(|t| self.accepted_tasks.contains(&t.id))
            {
                let id = phase.id.clone();
                self.accepted_phases.insert(id);
                return self.advance();
            }
        }
        self.step = match (phase, task) {
            (_, Some(_)) => MissionStep::ExecuteTask,
            (Some(_), None) => MissionStep::ReviewPhase,
            (None, None) => MissionStep::ReviewFinal,
        };
        self.step_review_confirmable = false;
    }

    pub fn checks(&self) -> &[MissionCheck] {
        match (self.step, self.cursor()) {
            (MissionStep::ExecuteTask, (_, Some(task))) => &task.checks,
            (MissionStep::ReviewPhase, (Some(phase), _)) => &phase.checks,
            (MissionStep::ReviewFinal, _) => self
                .plan
                .as_ref()
                .map_or(&[], |p| p.final_checks.as_slice()),
            _ => &[],
        }
    }

    pub fn missing(&self) -> Vec<MissionCheck> {
        self.checks()
            .iter()
            .filter(|check| {
                let required = match check.kind {
                    CheckKind::Review => EvidenceKind::ModelReview,
                    CheckKind::Manual | CheckKind::Executable => EvidenceKind::UserConfirmation,
                };
                !self
                    .evidence
                    .iter()
                    .any(|e| e.check_id == check.id && e.kind == required)
            })
            .cloned()
            .collect()
    }

    pub fn awaiting_user_verification(&self) -> bool {
        let missing = self.missing();
        let review_ready = if self.step == MissionStep::ReviewFinal {
            self.final_review_confirmable
        } else {
            self.step_review_confirmable
        };
        review_ready
            && !missing.is_empty()
            && missing.iter().all(|check| check.kind != CheckKind::Review)
    }

    pub fn verify_operation(&self, id: &str, revision: u64) -> OpenBitFunResult<bool> {
        if self.operations.get(id) == Some(&revision) {
            return Ok(false);
        }
        if self.operations.contains_key(id) || self.revision != revision || !text(id, 128) {
            return Err(invalid(format!(
                "Mission revision conflict; current revision is {}",
                self.revision
            )));
        }
        if self.operations.len() >= 4096 {
            return Err(invalid("Mission operation journal is full"));
        }
        Ok(true)
    }

    pub fn commit_operation(&mut self, id: String) {
        self.operations.insert(id, self.revision);
        self.revision += 1;
    }

    pub fn view(
        &self,
        goal: Option<&ThreadGoal>,
        running: bool,
        phase_id: Option<&str>,
        task_id: Option<&str>,
    ) -> OpenBitFunResult<MissionView> {
        let (current_phase, current_task) = self.cursor();
        let phases = self.plan.as_ref().map_or(&[][..], |p| p.phases.as_slice());
        let phase = phase_id
            .map(|id| {
                phases
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or_else(|| invalid("Unknown Mission phase"))
            })
            .transpose()?;
        let task = task_id
            .map(|id| {
                phases
                    .iter()
                    .filter(|p| phase.is_none_or(|scope| scope.id == p.id))
                    .flat_map(|p| &p.tasks)
                    .find(|t| t.id == id)
                    .ok_or_else(|| invalid("Unknown Mission task"))
            })
            .transpose()?;
        let evidence = match (phase, task) {
            (_, Some(task)) => &task.checks[..],
            (Some(phase), _) => &phase.checks[..],
            _ => self.checks(),
        };
        let mut accepted_task_ids: Vec<_> = self.accepted_tasks.iter().cloned().collect();
        accepted_task_ids.sort();
        let mut allowed_actions = match self.step {
            MissionStep::Planning if self.blocker.is_some() => {
                vec![MissionAction::Retry, MissionAction::Terminate]
            }
            MissionStep::Planning => vec![MissionAction::Terminate],
            MissionStep::AwaitingApproval if self.draft_preview.is_some() => vec![
                MissionAction::ApplyPreview,
                MissionAction::DiscardPreview,
                MissionAction::Terminate,
            ],
            MissionStep::AwaitingApproval => vec![
                MissionAction::Approve,
                MissionAction::Adjust,
                MissionAction::Terminate,
            ],
            MissionStep::Delivered | MissionStep::Terminated => vec![MissionAction::Clear],
            MissionStep::Cleared => vec![],
            _ if !running => vec![MissionAction::Resume, MissionAction::Terminate],
            _ => vec![MissionAction::Pause, MissionAction::Terminate],
        };
        let pending_checks = self.missing();
        if self.goal_id.is_some() && self.live() && self.awaiting_user_verification() && !running {
            allowed_actions.push(MissionAction::ConfirmEvidence);
        }
        Ok(MissionView {
            schema_version: self.schema_version,
            mission_id: self.mission_id.clone(),
            session_id: self.session_id.clone(),
            goal_id: self.goal_id.clone(),
            goal_status: goal
                .filter(|g| self.goal_id.as_ref() == Some(&g.goal_id))
                .map(|g| {
                    if !running && self.live() && g.is_active() {
                        ThreadGoalStatus::Paused
                    } else {
                        g.status
                    }
                }),
            revision: self.revision,
            plan_version: self.plan_version,
            mode: self.mode,
            objective: self.objective.clone(),
            sources: self.sources.clone(),
            step: self.step,
            current_phase_id: current_phase.map(|p| p.id.clone()),
            current_task_id: current_task.map(|t| t.id.clone()),
            active_task_ids: if !running
                || self.step != MissionStep::ExecuteTask
                || self.step_review_confirmable
            {
                Vec::new()
            } else if self.active_task_ids.is_empty() {
                current_task.into_iter().map(|t| t.id.clone()).collect()
            } else {
                self.active_task_ids.clone()
            },
            accepted_tasks: self.accepted_tasks.len(),
            total_tasks: phases.iter().map(|p| p.tasks.len()).sum(),
            accepted_phases: self.accepted_phases.len(),
            total_phases: phases.len(),
            phases: phases
                .iter()
                .map(|p| MissionPhaseSummary {
                    id: p.id.clone(),
                    title: p.title.clone(),
                    accepted_tasks: p
                        .tasks
                        .iter()
                        .filter(|t| self.accepted_tasks.contains(&t.id))
                        .count(),
                    total_tasks: p.tasks.len(),
                    accepted: self.accepted_phases.contains(&p.id),
                })
                .collect(),
            phase: phase.cloned(),
            task: task.cloned(),
            accepted_task_ids,
            pending_checks,
            evidence: self
                .evidence
                .iter()
                .filter(|e| evidence.iter().any(|check| check.id == e.check_id))
                .cloned()
                .collect(),
            allowed_actions,
            blocker: self.blocker.clone(),
            draft_plan: None,
            draft_preview: None,
        })
    }
}
