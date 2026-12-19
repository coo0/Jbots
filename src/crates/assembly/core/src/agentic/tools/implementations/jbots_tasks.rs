use super::{
    jbots_registry::{worker_for_task, Action, Reservation},
    jbots_worker, SessionControlTool, SessionMessageTool,
};
use crate::agentic::tools::framework::{
    PermissionIntent, Tool, ToolExposure, ToolRenderOptions, ToolResult, ToolUseContext,
    ValidationResult,
};
use crate::service_agent_runtime::CoreWorkspaceCatalogPort;
use crate::util::errors::{OpenBitFunError, OpenBitFunResult};
use openbitfun_core_types::WorkspaceKind;
use openbitfun_runtime_ports::{AgentWorkspaceCatalogEntry, AgentWorkspaceCatalogPort};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};

pub(crate) struct JBotsTasks;

#[derive(Eq, Hash, PartialEq)]
struct CallKey(String, String, String);

impl CallKey {
    fn from_context(ctx: &ToolUseContext) -> Option<Self> {
        Some(Self(
            ctx.session_id.clone()?,
            ctx.dialog_turn_id.clone()?,
            ctx.tool_call_id.clone()?,
        ))
    }
}

struct PreparedCall {
    input: Value,
    ops: Vec<Op>,
    intents: Vec<PermissionIntent>,
}

impl PreparedCall {
    fn check_input(&self, input: &Value) -> OpenBitFunResult<()> {
        if &self.input != input {
            return Err(OpenBitFunError::tool(
                "不能修改已预检的任务，请重新提交工具调用".to_string(),
            ));
        }
        Ok(())
    }
}

// Like other permission preparations, this is scoped to a single invocation
// and released by the tool pipeline, including when approval is denied.
static PREPARED: LazyLock<Mutex<HashMap<CallKey, PreparedCall>>> = LazyLock::new(Default::default);

fn workspace_match<'a>(
    catalog: &'a [AgentWorkspaceCatalogEntry],
    selector: &str,
) -> Result<&'a AgentWorkspaceCatalogEntry, &'static str> {
    let absolute = Path::new(selector).is_absolute();
    let eligible = catalog.iter().filter(|w| {
        w.kind == WorkspaceKind::Normal
            && w.remote.is_none()
            && w.binding_error.is_none()
            && Path::new(&w.root_path).is_absolute()
    });
    let mut matches = eligible.clone().filter(|w| {
        if absolute {
            w.root_path == selector
        } else {
            w.name == selector
        }
    });
    let workspace = matches
        .next()
        .ok_or("未找到已登记的本地项目，请核对名称或完整路径")?;
    if matches.next().is_some()
        || (!absolute
            && eligible
                .filter(|w| w.root_path == workspace.root_path)
                .nth(1)
                .is_some())
    {
        return Err("工作区匹配不唯一，请提供能唯一定位已登记本地项目的完整路径");
    }
    Ok(workspace)
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Op {
    task: String,
    action: String,
    #[serde(default)]
    version: u64,
    #[serde(default)]
    workspace: String,
    #[serde(skip)]
    workspace_id: Option<String>,
    #[serde(default)]
    message: String,
    title: Option<String>,
}
impl Op {
    fn kind(&self) -> Action {
        match self.action.as_str() {
            "create" => Action::Create,
            "revise" => Action::Revise,
            _ => Action::Cancel,
        }
    }
    fn parse(v: &Value) -> Result<Vec<Self>, String> {
        let ops: Vec<Self> =
            serde_json::from_value(v["tasks"].clone()).map_err(|e| e.to_string())?;
        let mut seen = HashSet::new();
        if !(1..=8).contains(&ops.len()) {
            return Err("每批 1–8 项".into());
        }
        for o in &ops {
            if o.task.is_empty()
                || o.task.chars().count() > 40
                || !o
                    .task
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
                || !seen.insert(&o.task)
            {
                return Err("任务名须简短、唯一且仅含字母、汉字、数字、横线或下划线".into());
            }
            if o.title.as_ref().is_some_and(|title| title.trim().is_empty()) {
                return Err("任务标题不能为空".into());
            }
            let valid = match o.action.as_str() {
                "create" => {
                    o.version == 0 && !o.workspace.trim().is_empty() && !o.message.trim().is_empty()
                }
                "revise" => o.version > 0 && o.workspace.is_empty() && !o.message.trim().is_empty(),
                "cancel" => o.version > 0 && o.workspace.is_empty() && o.message.is_empty() && o.title.is_none(),
                _ => false,
            };
            if !valid {
                return Err("创建需工作区和目标；修订需版本和新要求；取消仅需任务名和版本".into());
            }
        }
        Ok(ops)
    }

    fn resolve_workspace(
        &mut self,
        catalog: &[AgentWorkspaceCatalogEntry],
    ) -> OpenBitFunResult<()> {
        let workspace = workspace_match(catalog, &self.workspace)
            .map_err(|reason| OpenBitFunError::tool(format!("{}：{reason}", self.task)))?;
        self.workspace = workspace.root_path.clone();
        self.workspace_id = Some(workspace.workspace_id.clone());
        Ok(())
    }
}

async fn submit(ctx: ToolUseContext, owner: String, o: Op) -> Result<String, String> {
    let kind = o.kind();
    if kind == Action::Create && o.workspace_id.is_none() {
        return Err("缺少已预检的工作区绑定".into());
    }
    let name = &o.task;
    let reservation = Reservation::new(&owner, name, kind, o.version)
        .map_err(|e| format!("{name}：{e}"))?;
    let result = match kind {
        Action::Create => jbots_worker::create(
            ctx,
            o.workspace,
            o.workspace_id.expect("prepared create has a workspace ID"),
            o.message,
            o.title.unwrap_or_else(|| name.clone()),
            &reservation,
        )
        .await
        .map(|_| "已派发"),
        Action::Revise => jbots_worker::revise(ctx, o.message, o.title.filter(|title| {
            let label = title.trim().trim_start_matches("任务").trim();
            let subject = label.trim_start_matches(|c: char| "甲乙丙丁戊己庚辛壬癸".contains(c) || c.is_ascii_digit()).trim();
            !matches!(subject, "" | "修订版" | "修正版" | "更新版")
        }), &reservation)
            .await
            .map(|_| "修订已受理"),
        Action::Cancel => jbots_worker::cancel(ctx, &reservation)
            .await
            .map(|_| "已取消"),
    };
    let version = reservation.version;
    result
        .map(|text| format!("{name} v{version}：{text}"))
        .map_err(|why| format!("{name}：{why}"))
}

fn intents_for_ops(ops: &[Op], ctx: &ToolUseContext) -> OpenBitFunResult<Vec<PermissionIntent>> {
    let mut intents = Vec::new();
    let owner = ctx.session_id.as_deref().unwrap_or_default();
    for o in ops {
        let session_name = o.title.as_deref().unwrap_or(&o.task);
        let mut msg = json!({"workspace":o.workspace,"session_name":session_name});
        if o.kind() == Action::Create {
            if !Path::new(&o.workspace).is_absolute() {
                return Err(OpenBitFunError::tool(
                    "工作区须先解析为已登记的本地绝对路径".to_string(),
                ));
            }
            ctx.enforce_tool_runtime_restrictions("ListWorkspaces")?;
        } else {
            let worker = worker_for_task(owner, &o.task)
                .map_err(OpenBitFunError::tool)?
                .ok_or_else(|| OpenBitFunError::tool("未找到当前助理的任务".to_string()))?;
            msg = json!({"session_id":worker,"action":"cancel"});
            ctx.enforce_tool_runtime_restrictions("SessionControl")?;
            intents.extend(SessionControlTool::new().permission_intents(&msg, ctx)?);
        }
        if o.kind() != Action::Cancel {
            ctx.enforce_tool_runtime_restrictions("SessionMessage")?;
            intents.extend(SessionMessageTool::new().permission_intents(&msg, ctx)?);
        }
    }
    Ok(intents)
}

#[async_trait::async_trait]
impl Tool for JBotsTasks {
    fn name(&self) -> &str {
        "JBotsTasks"
    }
    async fn description(&self) -> OpenBitFunResult<String> {
        Ok("JBots 助理优先用此工具一次批量提交独立后台任务，替代 SessionMessage/SessionControl。普通问题直接回答。create：task 唯一短名，workspace 填已登记本地项目的准确名称（须唯一）或绝对路径，同名或不确定时用 ListWorkspaces 确认路径，message 完整目标和约束；创建或改变目标时用 title 简述业务对象和目标，不含编号或版本；用户指定的报告标题仅写入 message；revise：原 task、version 和完整新 message，省略 title 则保留原标题；cancel：原 task 和 version。版本从1开始。勿等待、轮询或重复派发，自动回报。".into())
    }
    fn short_description(&self) -> String {
        "批量管理后台任务".into()
    }
    fn default_exposure(&self) -> ToolExposure {
        ToolExposure::Direct
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object","required":["tasks"],"additionalProperties":false,"properties":{"tasks":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"object","additionalProperties":false,"properties":{"task":{"type":"string"},"action":{"type":"string","enum":["create","revise","cancel"]},"version":{"type":"integer"},"workspace":{"type":"string"},"message":{"type":"string"},"title":{"type":"string","description":"任务栏业务标题，不是报告名或修订标签"}},"required":["task","action"]}}}})
    }
    fn output_schema(&self) -> Value {
        json!({"type":"object","properties":{"receipt":{"type":"string"}}})
    }
    fn is_readonly(&self) -> bool {
        false
    }
    fn permission_intents(
        &self,
        v: &Value,
        ctx: &ToolUseContext,
    ) -> OpenBitFunResult<Vec<PermissionIntent>> {
        intents_for_ops(&Op::parse(v).map_err(OpenBitFunError::tool)?, ctx)
    }

    async fn prepare_permission_intents(
        &self,
        v: &Value,
        ctx: &ToolUseContext,
    ) -> OpenBitFunResult<Vec<PermissionIntent>> {
        if openbitfun_core_types::product_identity::product_id() != "jbots"
            || ctx.agent_type.as_deref() != Some("Claw")
            || ctx.is_remote()
        {
            return Err(OpenBitFunError::tool(
                "仅支持 JBots 助理管理本地后台任务".to_string(),
            ));
        }
        let key = CallKey::from_context(ctx)
            .ok_or_else(|| OpenBitFunError::tool("缺少任务权限预检的调用标识".to_string()))?;
        if let Some(prepared) = PREPARED.lock().unwrap().get(&key) {
            // Approval patches must not retarget an already planned call.
            prepared.check_input(v)?;
            return Ok(prepared.intents.clone());
        }

        let mut ops = Op::parse(v).map_err(OpenBitFunError::tool)?;
        if ops.iter().any(|op| op.kind() == Action::Create) {
            ctx.enforce_tool_runtime_restrictions("ListWorkspaces")?;
            ctx.enforce_tool_runtime_restrictions("SessionMessage")?;
            let catalog = CoreWorkspaceCatalogPort
                .list_workspaces()
                .await
                .map_err(|e| OpenBitFunError::tool(e.to_string()))?;
            for op in ops.iter_mut().filter(|op| op.kind() == Action::Create) {
                op.resolve_workspace(&catalog)?;
            }
        }
        let intents = intents_for_ops(&ops, ctx)?;
        let mut calls = PREPARED.lock().unwrap();
        let prepared = calls.entry(key).or_insert_with(|| PreparedCall {
            input: v.clone(),
            ops,
            intents,
        });
        prepared.check_input(v)?;
        Ok(prepared.intents.clone())
    }

    async fn release_permission_preparation(&self, _: &Value, ctx: &ToolUseContext) {
        if let Some(key) = CallKey::from_context(ctx) {
            PREPARED.lock().unwrap().remove(&key);
        }
    }

    async fn validate_input(&self, v: &Value, _: Option<&ToolUseContext>) -> ValidationResult {
        let message = Op::parse(v).err();
        ValidationResult {
            result: message.is_none(),
            error_code: message.as_ref().map(|_| 400),
            message,
            meta: None,
        }
    }
    fn render_tool_use_message(&self, _: &Value, _: &ToolRenderOptions) -> String {
        "提交后台任务".into()
    }
    async fn call_impl(
        &self,
        v: &Value,
        ctx: &ToolUseContext,
    ) -> OpenBitFunResult<Vec<ToolResult>> {
        if openbitfun_core_types::product_identity::product_id() != "jbots"
            || ctx.agent_type.as_deref() != Some("Claw")
        {
            return Err(OpenBitFunError::tool("仅允许 JBots 助理".to_string()));
        }
        let owner = ctx
            .session_id
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| OpenBitFunError::tool("缺少来源会话".to_string()))?;
        let ops = {
            let calls = PREPARED.lock().unwrap();
            let prepared = CallKey::from_context(ctx)
                .and_then(|key| calls.get(&key))
                .ok_or_else(|| OpenBitFunError::tool("缺少任务权限预检结果".to_string()))?;
            prepared.check_input(v)?;
            prepared.ops.clone()
        };
        // Only join scheduler admission, never a worker's execution or result.
        let jobs: Vec<_> = ops
            .into_iter()
            .map(|o| tokio::spawn(submit(ctx.clone(), owner.clone(), o)))
            .collect();
        let mut lines = Vec::new();
        let mut failed = false;
        for job in jobs {
            match job
                .await
                .unwrap_or_else(|_| Err("操作中断，状态未确认".into()))
            {
                Ok(text) => lines.push(text),
                Err(e) => {
                    failed = true;
                    lines.push(e);
                }
            }
        }
        if failed {
            return Err(OpenBitFunError::tool(format!(
                "{}。不要重复派发已受理的任务。",
                lines.join("；")
            )));
        }
        let receipt = lines.join("；");
        Ok(vec![ToolResult::ok(
            json!({"receipt":receipt}),
            Some(receipt),
        )])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbitfun_runtime_ports::AgentWorkspaceRemoteInfo;

    fn workspace(id: &str, name: &str) -> AgentWorkspaceCatalogEntry {
        let root_path = if cfg!(windows) {
            format!("C:\\projects\\{id}")
        } else {
            format!("/projects/{id}")
        };
        AgentWorkspaceCatalogEntry {
            workspace_id: id.into(),
            project_workspace_id: None,
            name: name.into(),
            kind: WorkspaceKind::Normal,
            root_path,
            last_accessed_at_ms: 0,
            remote: None,
            binding_error: None,
        }
    }

    #[test]
    fn exact_name_and_legacy_absolute_path_match_the_same_workspace() {
        let local = workspace("alpha", "设计 项目");
        let catalog = [local.clone(), workspace("beta", "设计 项目二")];
        assert_eq!(workspace_match(&catalog, "设计 项目"), Ok(&local));
        assert_eq!(workspace_match(&catalog, &local.root_path), Ok(&local));
        assert!(workspace_match(&catalog, "设计").is_err());
        assert!(workspace_match(&catalog, "alpha").is_err());
    }

    #[test]
    fn prepared_create_uses_the_pinned_path_and_rejects_retargeting() {
        let local = workspace("alpha", "项目");
        let input = json!({"tasks":[{
            "task": "检查",
            "action": "create",
            "workspace": "项目",
            "message": "检查项目"
        }]});
        let mut ops = Op::parse(&input).unwrap();
        let ctx = ToolUseContext::for_direct_execution(None, None, None, None);
        assert!(intents_for_ops(&ops, &ctx).is_err());
        ops[0]
            .resolve_workspace(std::slice::from_ref(&local))
            .unwrap();
        let intents = intents_for_ops(&ops, &ctx).unwrap();
        assert_eq!(intents[0].action, "session.message");
        assert_eq!(
            intents[0].resources,
            vec![format!("{}:session:检查", local.root_path)]
        );
        let prepared = PreparedCall {
            input: input.clone(),
            ops,
            intents,
        };
        assert_eq!(prepared.ops[0].workspace, local.root_path);
        assert_eq!(prepared.ops[0].workspace_id.as_deref(), Some("alpha"));
        assert!(prepared.check_input(&input).is_ok());
        let mut edited = input;
        edited["tasks"][0]["workspace"] = json!("另一个项目");
        assert!(prepared.check_input(&edited).is_err());
    }

    #[test]
    fn duplicate_names_require_an_absolute_path_that_is_itself_unique() {
        let first = workspace("alpha", "项目");
        let mut second = workspace("beta", "项目");
        let catalog = [first.clone(), second.clone()];
        assert!(workspace_match(&catalog, "项目")
            .unwrap_err()
            .contains("不唯一"));
        assert_eq!(workspace_match(&catalog, &first.root_path), Ok(&first));
        second.name = "别名".into();
        second.root_path = first.root_path.clone();
        let catalog = [first.clone(), second];
        assert!(workspace_match(&catalog, "项目").is_err());
        assert!(workspace_match(&catalog, &first.root_path).is_err());
    }

    #[test]
    fn only_valid_registered_local_projects_participate_in_matching() {
        let local = workspace("alpha", "项目");
        let mut remote = workspace("remote", "项目");
        remote.remote = Some(AgentWorkspaceRemoteInfo {
            connection_id: None,
            host: None,
        });
        let mut assistant = workspace("assistant", "项目");
        assistant.kind = WorkspaceKind::Assistant;
        let mut broken = workspace("broken", "项目");
        broken.binding_error = Some("invalid binding".into());
        let mut relative = workspace("relative", "项目");
        relative.root_path = "relative".into();
        let catalog = [remote, assistant, broken, relative, local.clone()];
        assert!(workspace_match(&catalog[..4], "项目").is_err());
        assert_eq!(workspace_match(&catalog, "项目"), Ok(&local));
    }
}
