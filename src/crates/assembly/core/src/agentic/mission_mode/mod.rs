//! JBots Mission policy. Goal owns runtime status, accounting and continuation.

mod model;
pub(crate) mod tools;

use crate::util::errors::{OpenBitFunError, OpenBitFunResult};
pub use model::*;
use serde_json::Value;

pub(crate) const KEY: &str = "jbots_mission_v1";
pub(crate) const PLANNING_PREFIX: &str = "jbots_mission_plan_";
pub(crate) const GET_TOOL: &str = "get_mission";
pub(crate) const UPDATE_TOOL: &str = "update_mission";

pub(crate) const RUN_GENERATION_KEY: &str = "missionRunGeneration";

pub(crate) fn is_goal_continuation(metadata: &Value) -> bool {
    metadata
        .get("threadGoalContinuation")
        .and_then(Value::as_bool)
        == Some(true)
        || metadata.get(RUN_GENERATION_KEY).is_some()
}

pub fn mission_supported() -> bool {
    openbitfun_core_types::product_identity::product_id() == "jbots"
}

#[derive(serde::Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum HostCommand {
    Create(CreateMissionRequest),
    Get(GetMissionRequest),
    Control(ControlMissionRequest),
}

fn parse_host_command(session_id: &str, mut request: Value) -> Result<HostCommand, String> {
    let fields = request
        .as_object_mut()
        .ok_or_else(|| "Mission request must be an object".to_owned())?;
    if session_id.trim().is_empty()
        || fields
            .get("sessionId")
            .is_some_and(|id| id.as_str() != Some(session_id))
    {
        return Err("Mission request does not match the routed session".into());
    }
    fields.insert("sessionId".into(), Value::String(session_id.to_owned()));
    serde_json::from_value(request).map_err(|error| error.to_string())
}

/// Execute on the node that owns `session_id`, after the host authorizes the
/// request. The session must be attached to the product's coordinator.
/// The request is flat: `command` (`create`, `get`, `control`) plus the fields
/// of the corresponding request type. An absent Mission is returned as null.
/// Remote hosts must use `mission_command_with_origin` instead.
pub async fn mission_command(session_id: &str, request: Value) -> Result<Value, String> {
    mission_command_with_origin(session_id, request, false).await
}

/// `peer_device_control` is trusted host routing information, not JSON input.
pub async fn mission_command_with_origin(
    session_id: &str,
    request: Value,
    peer_device_control: bool,
) -> Result<Value, String> {
    if !mission_supported() {
        return Err("Mission is not supported by this product".into());
    }
    let command = parse_host_command(session_id, request)?;
    let coordinator = crate::agentic::coordination::get_global_coordinator()
        .ok_or_else(|| "Mission runtime unavailable".to_owned())?;
    let response = match command {
        HostCommand::Create(request) => serde_json::to_value(
            coordinator
                .create_session_mission_with_origin(request, peer_device_control)
                .await
                .map_err(|error| error.to_string())?,
        ),
        HostCommand::Get(request) => serde_json::to_value(
            coordinator
                .get_session_mission(request)
                .await
                .map_err(|error| error.to_string())?,
        ),
        HostCommand::Control(request) => serde_json::to_value(
            coordinator
                .control_session_mission(request)
                .await
                .map_err(|error| error.to_string())?,
        ),
    };
    response.map_err(|error| error.to_string())
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mission_host_command_uses_the_routed_session_and_rejects_overrides() {
        let command = parse_host_command(
            "owned",
            json!({"command":"create", "objective":"Deliver", "operationId":"create-1"}),
        )
        .unwrap();
        assert!(matches!(command, HostCommand::Create(request)
            if request.session_id == "owned" && request.mode == MissionMode::Confirm));
        assert!(
            parse_host_command("owned", json!({"command":"get", "sessionId":"other"})).is_err()
        );
        assert!(parse_host_command("owned", json!({"command":"get", "sessionId":null})).is_err());
        assert!(parse_host_command("owned", json!({"command":"unknown"})).is_err());
        assert!(parse_host_command("", json!({"command":"get"})).is_err());
        assert!(parse_host_command("owned", json!({"command":"create", "objective":"Deliver", "operationId":"create-1", "peerDeviceControl":true})).is_err());
        assert!(
            matches!(parse_host_command("owned", json!({"command":"control", "missionId":"m", "expectedRevision":1, "operationId":"stop-1", "action":"pause"})).unwrap(), HostCommand::Control(request) if request.action == MissionAction::Pause)
        );
    }
}

pub(crate) fn planning_turn(turn_id: Option<&str>) -> bool {
    mission_supported() && turn_id.is_some_and(|id| id.starts_with(PLANNING_PREFIX))
}

pub(crate) fn invalid(message: impl Into<String>) -> OpenBitFunError {
    OpenBitFunError::Validation(message.into())
}

pub(crate) fn load(
    metadata: Option<&Value>,
    session_id: &str,
) -> OpenBitFunResult<Option<Mission>> {
    let Some(raw) = metadata.and_then(|value| value.get(KEY)) else {
        return Ok(None);
    };
    let record: Mission = serde_json::from_value(raw.clone())
        .map_err(|_| invalid("Mission record is unreadable; original data preserved"))?;
    if record.schema_version != 1 || record.session_id != session_id {
        return Err(invalid(
            "Unsupported Mission record version or session binding",
        ));
    }
    if let Some(plan) = &record.plan {
        plan.validate(&record.sources)?;
    }
    if let Some(preview) = &record.draft_preview {
        if record.step != MissionStep::AwaitingApproval
            || record.plan.is_none()
            || record.goal_id.is_some()
        {
            return Err(invalid(
                "Mission preview is not bound to an unapproved draft",
            ));
        }
        preview.validate(&record.sources)?;
    }
    Ok(Some(record))
}

pub(crate) fn guard_goal_write(
    metadata: Option<&Value>,
    session_id: &str,
    next: Option<&crate::agentic::goal_mode::ThreadGoal>,
) -> OpenBitFunResult<()> {
    use crate::agentic::goal_mode::{thread_goal_from_custom_metadata, ThreadGoalStatus};
    let Some(record) = load(metadata, session_id)? else {
        return Ok(());
    };
    if record.step == MissionStep::Cleared {
        return Ok(());
    }
    let old = thread_goal_from_custom_metadata(metadata);
    if let (Some(old), Some(next)) = (&old, next) {
        let same = old.goal_id == next.goal_id
            && old.objective == next.objective
            && old.token_budget == next.token_budget;
        let allowed_status = old.status == next.status
            || (record.live()
                && matches!(
                    next.status,
                    ThreadGoalStatus::Paused
                        | ThreadGoalStatus::Blocked
                        | ThreadGoalStatus::UsageLimited
                        | ThreadGoalStatus::BudgetLimited
                ));
        if record.goal_id.as_ref() == Some(&old.goal_id)
            && same
            && allowed_status
            && (mission_supported() || !next.is_active())
        {
            return Ok(());
        }
    }
    Err(invalid("Mission owns this Goal; use Mission controls to resume, terminate or clear, and satisfy its checks before delivery"))
}

pub const MISSION_UPDATED_EVENT: &str = "agentic://mission-updated";

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionUpdated {
    pub session_id: String,
    pub mission_id: String,
    pub revision: u64,
    pub step: MissionStep,
    pub current_phase_id: Option<String>,
    pub current_task_id: Option<String>,
}

fn events() -> &'static tokio::sync::broadcast::Sender<MissionUpdated> {
    static EVENTS: std::sync::OnceLock<tokio::sync::broadcast::Sender<MissionUpdated>> =
        std::sync::OnceLock::new();
    EVENTS.get_or_init(|| tokio::sync::broadcast::channel(128).0)
}

/// Host bridges announce on `MISSION_UPDATED_EVENT`. Lagged subscribers must
/// reread the owning session; the event is not a durable replication protocol.
pub fn subscribe_mission_updates() -> tokio::sync::broadcast::Receiver<MissionUpdated> {
    events().subscribe()
}

pub(crate) fn notify(record: &Mission) {
    let (phase, task) = record.cursor();
    let _ = events().send(MissionUpdated {
        session_id: record.session_id.clone(),
        mission_id: record.mission_id.clone(),
        revision: record.revision,
        step: record.step,
        current_phase_id: phase.map(|p| p.id.clone()),
        current_task_id: task.map(|t| t.id.clone()),
    });
}

#[derive(Clone)]
pub(crate) struct ReadReceipt {
    pub path: String,
    pub digest: [u8; 32],
    pub full: bool,
}

type Receipts = std::collections::BTreeMap<String, ReadReceipt>;
fn read_receipts() -> &'static dashmap::DashMap<(String, String), Receipts> {
    static RECEIPTS: std::sync::OnceLock<dashmap::DashMap<(String, String), Receipts>> =
        std::sync::OnceLock::new();
    RECEIPTS.get_or_init(dashmap::DashMap::new)
}

pub(crate) fn record_read(
    context: &crate::agentic::tools::framework::ToolUseContext,
    path: String,
    digest: [u8; 32],
    full: bool,
) {
    if !context.custom_data.contains_key(tools::SCOPE_CONTEXT) {
        return;
    }
    let Some(workspace) = &context.workspace else {
        return;
    };
    let relative = if workspace.is_remote() {
        let root = workspace.root_path_string();
        path.strip_prefix(root.trim_end_matches('/'))
            .and_then(|tail| tail.strip_prefix('/'))
            .map(str::to_owned)
    } else {
        std::path::Path::new(&path)
            .strip_prefix(workspace.root_path())
            .ok()
            .and_then(|path| path.to_str())
            .map(|path| {
                if cfg!(windows) {
                    path.replace('\\', "/")
                } else {
                    path.to_owned()
                }
            })
    };
    let Some(path) = relative.filter(|path| {
        !path.is_empty() && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
    }) else {
        return;
    };
    if let (Some(session), Some(turn), Some(call)) = (
        &context.session_id,
        &context.dialog_turn_id,
        &context.tool_call_id,
    ) {
        let mut receipts = read_receipts()
            .entry((session.clone(), turn.clone()))
            .or_default();
        if receipts.len() < 256 {
            receipts.insert(call.clone(), ReadReceipt { path, digest, full });
        }
    }
}

#[cfg(test)]
pub(crate) fn seed_read_receipt(session: &str, turn: &str, call: &str, receipt: ReadReceipt) {
    read_receipts()
        .entry((session.to_owned(), turn.to_owned()))
        .or_default()
        .insert(call.to_owned(), receipt);
}

pub(crate) fn turn_reads(session: &str, turn: &str) -> Receipts {
    read_receipts()
        .get(&(session.to_owned(), turn.to_owned()))
        .map(|item| item.value().clone())
        .unwrap_or_default()
}

pub(crate) fn clear_turn_reads(session: &str, turn: &str) {
    read_receipts().remove(&(session.to_owned(), turn.to_owned()));
}
