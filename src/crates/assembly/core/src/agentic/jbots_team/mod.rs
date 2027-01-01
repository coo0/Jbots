//! JBots team orchestration. Only the owning runtime may open its private store.
//! Transport handlers must authorize the actor and resolve the canonical project
//! before invoking this module; none of the actor types are wire inputs.

mod bootstrap;
mod command;
mod documents;
#[cfg(feature = "git")]
mod git;
pub(crate) mod guard;
mod host;
mod inspection;
mod native;
mod service;
mod store;
#[cfg(test)]
mod tests;
pub(crate) mod tools;
pub(crate) mod turns;

pub(crate) use host::active_service;

#[cfg(feature = "remote-connect")]
pub use bootstrap::mount_local_team;
pub use bootstrap::{local_team_availability, local_team_command_on, local_team_project_lookup_on};
pub use command::{team_command, with_user_team_command_context};
#[cfg(feature = "git")]
pub use git::NativeGit;
pub use host::{team_command_on, team_host_on, wire, TeamHost, TeamHostAuthority, TeamUserScope};
pub use native::{CoordinatorTeamSessions, RunningTurnRecovery, TeamTurnPort};
pub use service::TeamService;
pub use tools::reply_local_team_member_permission;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type TeamResult<T> = Result<T, TeamError>;

#[derive(Debug, thiserror::Error)]
pub enum TeamError {
    #[error("Team operation denied: {0}")]
    Denied(&'static str),
    #[error("Team state changed: {0}")]
    Conflict(&'static str),
    #[error("Team record not found: {0}")]
    NotFound(&'static str),
    #[error("Invalid team request: {0}")]
    Invalid(&'static str),
    #[error("Team capability unavailable: {0}")]
    Unavailable(&'static str),
    #[error("Team storage failed: {0}")]
    Storage(String),
    #[error("Team adapter failed: {0}")]
    Adapter(String),
}

/// Resolved by the owning runtime, never assembled from untrusted wire fields.
/// Aliases and managed execution trees must resolve to the same project key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectKey {
    pub owner_runtime_id: String,
    pub canonical_workspace_id: String,
    pub repo_identity: String,
}

impl ProjectKey {
    fn same_workspace(&self, other: &Self) -> bool {
        self.owner_runtime_id == other.owner_runtime_id
            && self.canonical_workspace_id == other.canonical_workspace_id
    }
}

// Real Git identities are absolute paths. Keep the persisted key shape intact.
const NON_GIT_PROJECT: &str = "non-git";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamProjectLookup {
    pub team_id: String,
    pub lead_session_id: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub member_sessions: BTreeMap<String, MemberLabel>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberLabel {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleBinding {
    pub session_id: String,
    pub epoch: u64,
}

/// Session identities come from the runtime or its authenticated owner, not tool
/// arguments. User authority is distinct from supervisor authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum TeamActor {
    User {
        actor_id: String,
    },
    Lead(RoleBinding),
    Member {
        binding: RoleBinding,
        turn_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: String,
    pub name: String,
    pub responsibility: String,
    pub binding: RoleBinding,
    pub ready: bool,
    pub retired: bool,
    pub provisioning_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSpec {
    pub member_id: String,
    pub request_ref: String,
    pub objective: String,
    pub dependencies: Vec<String>,
    pub scope: Vec<String>,
    pub checks: Vec<String>,
    pub kind: TaskKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Analysis,
    Code,
}

/// Opaque references issued by the resource owner, never paths from a model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRef {
    pub handle: String,
    pub baseline_ref: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryEvidence {
    pub summary: String,
    pub change_ref: Option<String>,
    pub source_digest: Option<String>,
    pub artifacts: Vec<String>,
    pub artifact_digest: Option<String>,
    pub checks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub version: u64,
    pub attempt: u64,
    pub evidence: DeliveryEvidence,
    pub review: Option<ReviewDecision>,
    pub feedback: Option<String>,
    pub approval: Option<Approval>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDecision {
    pub passed: bool,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub id: String,
    pub actor_id: String,
    pub version: u64,
    pub source_digest: String,
    pub artifact_digest: Option<String>,
    pub approved_at_unix_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitReceipt {
    pub commit_id: String,
    pub parent_id: String,
    pub source_digest: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Preparing,
    Starting,
    Running,
    Releasing,
    TechnicalReview,
    AwaitingUser,
    Blocked,
    Cancelling,
    Integrating,
    Cleaning,
    Completed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamTask {
    pub id: String,
    pub spec: TaskSpec,
    pub state: TaskState,
    pub attempt: u64,
    pub turn_id: Option<String>,
    pub worktree: Option<WorktreeRef>,
    pub deliveries: Vec<Delivery>,
    pub note: Option<String>,
    pub commit: Option<CommitReceipt>,
    pub effect_error: Option<String>,
    pub changed_at: u64,
    release_to: Option<TaskState>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamView {
    pub id: String,
    pub project: ProjectKey,
    pub lead: RoleBinding,
    pub original_mode: String,
    pub revision: u64,
    pub dissolved: bool,
    pub members: BTreeMap<String, Member>,
    pub tasks: BTreeMap<String, TeamTask>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionRole {
    Lead(RoleBinding),
    Member {
        member_id: String,
        binding: RoleBinding,
    },
    Former {
        member_id: Option<String>,
        successor_session_id: Option<String>,
    },
}

impl SessionRole {
    pub fn is_internal(&self) -> bool {
        matches!(
            self,
            Self::Member { .. }
                | Self::Former {
                    member_id: Some(_),
                    ..
                }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamProjection {
    pub can_create_team: bool,
    pub role: Option<SessionRole>,
    pub pending_user_count: usize,
    pub task_count: usize,
    pub completed_task_count: usize,
    pub member_rows: Vec<TeamMemberRow>,
    pub working: bool,
    pub can_add_member: bool,
    pub team: Option<TeamView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemberRow {
    pub member: Member,
    pub state: TeamMemberState,
}

/// Display priority within a single dispatch, lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamMemberState {
    Idle,
    Queued,
    TechnicalReview,
    AwaitingUser,
    Blocked,
    Working,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberDraft {
    pub name: String,
    pub responsibility: String,
}

impl MemberDraft {
    fn validate(&self) -> TeamResult<()> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 120
            || self.responsibility.trim().is_empty()
            || self.responsibility.chars().count() > 600
            || self
                .name
                .chars()
                .chain(self.responsibility.chars())
                .any(char::is_control)
        {
            return Err(TeamError::Invalid("member name or responsibility"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mutation {
    pub operation_id: String,
    /// None for activation; otherwise must match the current team even when
    /// an old team's revision happens to match a newly activated team.
    pub expected_team_id: Option<String>,
    pub expected_revision: u64,
    pub action: TeamAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TeamAction {
    Activate {
        #[serde(alias = "session_id")]
        session_id: String,
    },
    AddMember {
        name: String,
        responsibility: String,
    },
    // Only the native permission pipeline can assemble this mutation.
    #[serde(skip_deserializing)]
    AddMembers {
        members: Vec<MemberDraft>,
    },
    EditMember {
        member_id: String,
        name: String,
        responsibility: String,
    },
    RemoveMember {
        #[serde(alias = "member_id")]
        member_id: String,
    },
    Dissolve,
    Dispatch {
        spec: TaskSpec,
    },
    Report {
        #[serde(alias = "task_id")]
        task_id: String,
        attempt: u64,
        report: TaskReport,
    },
    Review {
        #[serde(alias = "task_id")]
        task_id: String,
        version: u64,
        decision: ReviewDecision,
    },
    /// Records a read-only candidate confirmation, never a Git approval.
    AcceptCandidate {
        versions: BTreeMap<String, u64>,
        candidate_digest: String,
    },
    Accept {
        #[serde(alias = "task_id")]
        task_id: String,
        version: u64,
        #[serde(alias = "source_digest")]
        source_digest: String,
        #[serde(alias = "artifact_digest")]
        artifact_digest: Option<String>,
    },
    Reject {
        #[serde(alias = "task_id")]
        task_id: String,
        version: u64,
        feedback: String,
    },
    Resume {
        #[serde(alias = "task_id")]
        task_id: String,
    },
    Cancel {
        #[serde(alias = "task_id")]
        task_id: String,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum TaskReport {
    Progress(String),
    Blocked(String),
    Delivery(DeliveryEvidence),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationReceipt {
    pub team_id: String,
    pub revision: u64,
    pub object_id: Option<String>,
}

/// Native lead-tool mutation, not an action accepted by the user command API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BatchMutation {
    pub operation_id: String,
    pub expected_team_id: String,
    pub expected_revision: u64,
    pub action: TeamBatch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum TeamBatch {
    Dispatch(Vec<TaskSpec>),
    Review(Vec<TaskReview>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TaskReview {
    pub task_id: String,
    pub version: u64,
    pub decision: ReviewDecision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchMutationReceipt {
    pub team_id: String,
    pub revision: u64,
    pub object_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskExecution {
    pub project: ProjectKey,
    pub team_id: String,
    pub lead: RoleBinding,
    pub member: RoleBinding,
    pub task: TeamTask,
}

/// All side effects must be recoverable by stable operation ID, including
/// failures after the side effect but before its receipt. A start must never
/// create a second turn when its outcome is uncertain.
#[async_trait]
pub trait TeamSessionPort: Send + Sync {
    /// Return the mode of an eligible persisted native session in this project.
    async fn verify_session(&self, project: &ProjectKey, session_id: &str) -> TeamResult<String>;
    /// Re-read the resident and durable first-send facts while holding the admission fence.
    async fn verify_activation(&self, project: &ProjectKey, session_id: &str)
        -> TeamResult<String>;
    /// A nonblocking scheduler admission fence held through the role transaction.
    fn lock_idle_session(&self, session_id: &str) -> TeamResult<Box<dyn Send>>;
    /// Fence competing session writes until activation commits; not used on reads.
    async fn lock_activation_storage(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<Box<dyn Send>>;
    async fn ensure_member(
        &self,
        project: &ProjectKey,
        lead: &RoleBinding,
        member: &Member,
    ) -> TeamResult<()>;
    fn supports_task(&self, project: &ProjectKey, kind: TaskKind) -> bool;
    /// Use the existing scheduler and the preallocated task turn ID. A code
    /// task must resolve all tool execution to the verified worktree; analysis
    /// must enforce read-only execution. Gate every admission/replay by ticket.
    async fn start(&self, operation_id: &str, execution: &TaskExecution) -> TeamResult<()>;
    /// Revoke queued admissions and drain execution before returning success.
    /// For a report, wait for normal settlement; for cancel, stop this attempt.
    /// Also release registered run resources, never the worktree/artifacts.
    async fn release(
        &self,
        operation_id: &str,
        execution: &TaskExecution,
        cancel: bool,
    ) -> TeamResult<()>;
}

#[async_trait]
pub trait TeamGitPort: Send + Sync {
    fn supports(&self, project: &ProjectKey) -> bool;
    /// Return the same owned worktree/baseline on retry. No control-host fallback.
    async fn prepare(
        &self,
        operation_id: &str,
        execution: &TaskExecution,
    ) -> TeamResult<WorktreeRef>;
    /// Serialize per actual repo; recheck approved evidence, target HEAD,
    /// baseline and scopes, preserve unrelated index/worktree changes and hooks.
    /// Verify the commit and recover its receipt on retry. Must never push.
    async fn integrate(
        &self,
        operation_id: &str,
        execution: &TaskExecution,
        approval: &Approval,
    ) -> TeamResult<CommitReceipt>;
    /// Only after the verified commit receipt is durable, and only resources
    /// positively identified as owned by this task with no unique work left.
    async fn cleanup(
        &self,
        operation_id: &str,
        execution: &TaskExecution,
        commit: &CommitReceipt,
    ) -> TeamResult<()>;
}
