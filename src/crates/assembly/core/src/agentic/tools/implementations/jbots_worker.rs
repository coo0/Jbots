//! Background worker execution for the already-authorized JBotsTasks tool.

use super::jbots_registry::{jbots_finish_task, Reservation};
use crate::agentic::coordination::{
    get_global_coordinator, get_global_scheduler, DialogSubmissionPolicy, DialogTriggerSource,
};
use crate::agentic::tools::framework::ToolUseContext;
use crate::service_agent_runtime::{CoreServiceAgentRuntime, CoreWorkspaceCatalogPort};
use openbitfun_agent_runtime::sdk::AgentRuntime;
use openbitfun_agent_runtime::user_questions::USER_INPUT_AVAILABLE_CONTEXT_KEY;
use openbitfun_core_types::WorkspaceKind;
use openbitfun_runtime_ports::{
    AgentDialogPrependedReminder, AgentDialogTurnRequest, AgentSessionCreateRequest,
    AgentSessionReplyRoute, AgentSessionWorkspaceBinding, AgentSessionWorkspaceRequest,
    AgentWorkspaceCatalogPort, DialogSubmitOutcome,
};
use serde_json::json;
use std::time::Duration;

const CANCEL_WAIT_TIMEOUT: Duration = Duration::from_secs(3);
const STANDARD: &str = "Standard";

fn source_route(ctx: &ToolUseContext) -> Result<AgentSessionReplyRoute, String> {
    if openbitfun_core_types::product_identity::product_id() != "jbots"
        || ctx.agent_type.as_deref() != Some("Claw")
        || ctx.is_remote()
    {
        return Err("仅支持 JBots 助理向本地项目派发后台任务".into());
    }
    let source_session_id = ctx.session_id.as_deref().ok_or("缺少来源会话")?;
    openbitfun_core_types::validate_session_id(source_session_id)?;
    let workspace = ctx.workspace_root().ok_or("缺少来源工作区")?;
    Ok(AgentSessionReplyRoute {
        source_session_id: source_session_id.to_owned(),
        source_workspace_path: workspace.to_string_lossy().into_owned(),
        source_remote_connection_id: None,
        source_remote_ssh_host: None,
    })
}

fn runtime() -> Result<AgentRuntime, String> {
    let coordinator = get_global_coordinator().ok_or("会话协调器未初始化")?;
    let scheduler = get_global_scheduler().ok_or("会话调度器未初始化")?;
    CoreServiceAgentRuntime::agent_runtime_with_dialog_turns(coordinator, scheduler)
}

async fn submit(
    runtime: &AgentRuntime,
    ctx: &ToolUseContext,
    route: AgentSessionReplyRoute,
    session_id: String,
    binding: AgentSessionWorkspaceBinding,
    message: String,
    title: String,
    reservation: &Reservation,
) -> Result<(), String> {
    if binding.workspace_id.is_none()
        || binding.remote_connection_id.is_some()
        || binding.remote_ssh_host.is_some()
    {
        return Err("后台 Worker 必须绑定本地项目".into());
    }
    // Same scheduler and reply route as SessionMessage. Do not transfer the
    // caller's approvals, arbitrary metadata or interactive tool handles.
    let mut metadata = serde_json::Map::new();
    metadata.insert(USER_INPUT_AVAILABLE_CONTEXT_KEY.into(), json!(false));
    let peer_key =
        openbitfun_agent_runtime::remote_file_delivery::TOOL_CONTEXT_PEER_DEVICE_CONTROL_KEY;
    if let Some(peer_origin) = ctx
        .custom_data
        .get(peer_key)
        .and_then(|value| value.as_bool())
    {
        metadata.insert(peer_key.into(), json!(peer_origin));
    }
    let turn_id = uuid::Uuid::new_v4().to_string();
    // Admission can finish before it returns, so publish the exact turn first.
    reservation.register(
        session_id.clone(),
        binding.workspace_id.clone().expect("checked local workspace ID"),
        turn_id.clone(),
        title,
    )?;
    let outcome = runtime
        .submit_dialog_turn(AgentDialogTurnRequest {
            session_id: session_id.clone(),
            message: message.clone(),
            output_schema: None,
            original_message: Some(message),
            turn_id: Some(turn_id.clone()),
            execution: Default::default(),
            agent_type: STANDARD.into(),
            workspace_path: Some(binding.workspace_path),
            workspace_id: binding.workspace_id,
            remote_connection_id: None,
            remote_ssh_host: None,
            policy: DialogSubmissionPolicy::for_source(DialogTriggerSource::AgentSession),
            reply_route: Some(route),
            prepended_reminders: vec![AgentDialogPrependedReminder {
                kind: "session_message_request".into(),
                text: "This request was sent by another agent, not human user. Do not use interactive tools for this request. In particular, do not call AskUserQuestion.".into(),
            }],
            attachments: Vec::new(),
            metadata,
        })
        .await;
    match outcome {
        Ok(DialogSubmitOutcome::Started { turn_id: accepted, .. }
        | DialogSubmitOutcome::Queued { turn_id: accepted, .. }) if accepted == turn_id => Ok(()),
        outcome => {
            jbots_finish_task(&session_id, &turn_id, "failed");
            match outcome {
                Err(error) => Err(CoreServiceAgentRuntime::runtime_error_message(error)),
                Ok(_) => Err("调度器返回了不同的 Worker 轮次".into()),
            }
        }
    }
}

async fn stop_worker_turn(owner: &str, session_id: &str, turn_id: &str) -> Result<(), String> {
    let scheduler = get_global_scheduler().ok_or("会话调度器未初始化")?;
    scheduler
        .stop_jbots_worker_turn(owner, session_id, turn_id, CANCEL_WAIT_TIMEOUT)
        .await
}

pub(super) async fn create(
    ctx: ToolUseContext,
    workspace: String,
    workspace_id: String,
    message: String,
    title: String,
    reservation: &Reservation,
) -> Result<(), String> {
    let route = source_route(&ctx)?;
    for tool in ["SessionMessage", "ListWorkspaces"] {
        ctx.enforce_tool_runtime_restrictions(tool)
            .map_err(|error| error.to_string())?;
    }
    if message.trim().is_empty() || title.trim().is_empty() {
        return Err("Worker 标题和任务要求不能为空".into());
    }
    if !std::path::Path::new(&workspace).is_absolute() {
        return Err("Worker 需要已预检的本地绝对路径".into());
    }
    let catalog = CoreWorkspaceCatalogPort
        .list_workspaces()
        .await
        .map_err(|error| error.to_string())?;
    let mut matches = catalog.iter().filter(|entry| {
        entry.root_path == workspace
            && entry.kind == WorkspaceKind::Normal
            && entry.remote.is_none()
            && entry.binding_error.is_none()
    });
    let entry = matches
        .next()
        .ok_or("Worker 需要已登记本地项目的完整路径")?;
    if matches.next().is_some() || entry.workspace_id != workspace_id {
        return Err("已授权的本地项目绑定发生变化，请重新提交任务".into());
    }
    let runtime = runtime()?;
    let mut metadata = serde_json::Map::new();
    metadata.insert(
        "createdBy".into(),
        json!(format!("session-{}", route.source_session_id)),
    );
    let session = runtime
        .create_session(AgentSessionCreateRequest {
            session_name: title.clone(),
            agent_type: STANDARD.into(),
            agent_route_key: None,
            workspace_path: Some(workspace.clone()),
            project_workspace_path: Some(workspace.clone()),
            execution_target: None,
            workspace_id: Some(workspace_id.clone()),
            remote_connection_id: None,
            remote_ssh_host: None,
            model_id: None,
            metadata,
        })
        .await
        .map_err(CoreServiceAgentRuntime::runtime_error_message)?;
    if session.agent_type != STANDARD {
        return Err("未创建 Standard Worker 会话".into());
    }
    let session_id = session.session_id;
    let binding = resolve_binding(&runtime, &session_id).await?;
    if binding.workspace_id.as_deref() != Some(workspace_id.as_str())
        || binding.workspace_path != workspace
    {
        return Err("Worker 未绑定到已授权项目".into());
    }
    submit(&runtime, &ctx, route, session_id, binding, message, title, reservation).await
}

async fn resolve_binding(
    runtime: &AgentRuntime,
    session_id: &str,
) -> Result<AgentSessionWorkspaceBinding, String> {
    runtime
        .resolve_session_workspace_binding(AgentSessionWorkspaceRequest {
            session_id: session_id.into(),
        })
        .await
        .map_err(CoreServiceAgentRuntime::runtime_error_message)?
        .ok_or_else(|| "无法解析 Worker 的工作区".into())
}

pub(super) async fn revise(
    ctx: ToolUseContext,
    message: String,
    title: Option<String>,
    reservation: &Reservation,
) -> Result<(), String> {
    let route = source_route(&ctx)?;
    for tool in ["SessionControl", "SessionMessage"] {
        ctx.enforce_tool_runtime_restrictions(tool)
            .map_err(|error| error.to_string())?;
    }
    if message.trim().is_empty() {
        return Err("Worker 的新要求不能为空".into());
    }
    let worker = reservation.previous_for_owner(&route.source_session_id)?;
    let session_id = &worker.worker_id;
    let runtime = runtime()?;
    let binding = resolve_binding(&runtime, session_id).await?;
    if binding.workspace_id.as_deref() != Some(worker.workspace_id.as_str())
        || binding.remote_connection_id.is_some()
        || binding.remote_ssh_host.is_some()
    {
        return Err("Worker 的工作区绑定已变化".into());
    }
    if runtime
        .resolve_session_agent_type(session_id)
        .await
        .map_err(CoreServiceAgentRuntime::runtime_error_message)?
        .as_deref()
        != Some(STANDARD)
    {
        return Err("Worker 已不再是 Standard 会话".into());
    }
    stop_worker_turn(&route.source_session_id, session_id, &worker.turn_id).await?;
    submit(
        &runtime,
        &ctx,
        route,
        session_id.clone(),
        binding,
        message,
        title.unwrap_or_else(|| worker.title.clone()),
        reservation,
    )
    .await
}

pub(super) async fn cancel(ctx: ToolUseContext, reservation: &Reservation) -> Result<(), String> {
    let route = source_route(&ctx)?;
    ctx.enforce_tool_runtime_restrictions("SessionControl")
        .map_err(|error| error.to_string())?;
    let worker = reservation.previous_for_owner(&route.source_session_id)?;
    stop_worker_turn(&route.source_session_id, &worker.worker_id, &worker.turn_id).await?;
    reservation.confirm_cancel(&worker.worker_id, &worker.turn_id)
}
