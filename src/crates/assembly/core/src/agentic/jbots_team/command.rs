use super::*;
use serde_json::Value;
use std::{future::Future, sync::Arc};

struct UserCommandContext {
    service: Arc<TeamService>,
    project: ProjectKey,
    session_id: String,
    actor_id: String,
}

tokio::task_local! {
    static USER_COMMAND: UserCommandContext;
}

/// Scope the two-argument entry point to a single authorized user request.
/// The host must resolve the session, runtime/project and user independently
/// of the request JSON. Never install this context for Agent tools or bots.
pub async fn with_user_team_command_context<T>(
    service: Arc<TeamService>,
    project: ProjectKey,
    session_id: String,
    actor_id: String,
    command: impl Future<Output = T>,
) -> T {
    USER_COMMAND
        .scope(
            UserCommandContext {
                service,
                project,
                session_id,
                actor_id,
            },
            command,
        )
        .await
}

/// Shared desktop/CLI command. Without a verified host context it fails closed.
pub async fn team_command(session_id: &str, request: Value) -> Result<Value, String> {
    let (service, project, actor) = USER_COMMAND
        .try_with(|context| {
            (context.session_id == session_id).then(|| {
                (
                    context.service.clone(),
                    context.project.clone(),
                    TeamActor::User {
                        actor_id: context.actor_id.clone(),
                    },
                )
            })
        })
        .map_err(|_| {
            "unsupported_in_native_host: jbots_team requires an authorized team runtime".to_owned()
        })?
        .ok_or_else(|| TeamError::Denied("command session mismatch").to_string())?;
    service
        .team_command(&project, session_id, &actor, request)
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommandRequest {
    session_id: Option<String>,
    // Restore/routing hint for the host; never evidence of project ownership.
    #[serde(rename = "workspaceId")]
    _workspace_hint: Option<String>,
    mutation: Option<Mutation>,
    inspect: Option<inspection::Selection>,
    #[serde(default)]
    documents: bool,
    #[serde(default)]
    initialize_documents: bool,
}

impl TeamService {
    /// A view uses `{}` (optionally `sessionId` and `workspaceId`); a write
    /// uses `{ "mutation": { "operationId", "expectedTeamId",
    /// "expectedRevision", "action" } }`. Effects are driven separately by
    /// the owning runtime after the receipt is durable.
    pub async fn team_command(
        &self,
        project: &ProjectKey,
        session_id: &str,
        actor: &TeamActor,
        request: Value,
    ) -> Result<Value, String> {
        self.execute_command(project, session_id, actor, request)
            .await
            .map_err(|error| error.to_string())
    }

    async fn execute_command(
        &self,
        project: &ProjectKey,
        session_id: &str,
        actor: &TeamActor,
        request: Value,
    ) -> TeamResult<Value> {
        openbitfun_core_types::validate_session_id(session_id)
            .map_err(|_| TeamError::Invalid("session ID"))?;
        let request: CommandRequest =
            serde_json::from_value(request).map_err(|_| TeamError::Invalid("command payload"))?;
        if request
            .session_id
            .as_deref()
            .is_some_and(|id| id != session_id)
        {
            return Err(TeamError::Denied("command session mismatch"));
        }
        match actor {
            TeamActor::User { actor_id } if !actor_id.trim().is_empty() => (),
            TeamActor::Lead(binding) | TeamActor::Member { binding, .. }
                if binding.session_id == session_id =>
            {
                ()
            }
            _ => return Err(TeamError::Denied("command actor mismatch")),
        }
        if request.inspect.is_some() || request.documents || request.initialize_documents {
            if !matches!(actor, TeamActor::User { .. })
                || request.mutation.is_some()
                || request.inspect.is_some() as u8
                    + request.documents as u8
                    + request.initialize_documents as u8
                    != 1
            {
                return Err(TeamError::Denied("single local team request required"));
            }
            let view = self
                .view(project, Some(session_id))?
                .team
                .filter(|t| t.lead.session_id == session_id && !t.dissolved)
                .ok_or(TeamError::Denied("current supervisor required"))?;
            let host = inspection::host()?;
            host.verify_local_session(project, session_id).await?;
            let text = if let Some(selection) = request.inspect {
                let (text, digest) =
                    inspection::full_diff(&host, &view, selection.task_ids, 1024 * 1024).await?;
                return Ok(serde_json::json!({"text":text,"candidateDigest":digest}));
            } else {
                let root = inspection::root(&view).await?;
                tokio::task::spawn_blocking(move || -> TeamResult<String> {
                    if request.initialize_documents {
                        documents::ensure(&root, &view)?;
                    }
                    let mut text = documents::context(&root, &view, None)?;
                    for (id, member) in &view.members {
                        if member.retired {
                            continue;
                        }
                        let path = format!("members/{id}.md");
                        match documents::read(&root, &path) {
                            Ok(doc) => {
                                text.push_str(&format!("\n--- {path} ---\n{}\n", doc.content))
                            }
                            Err(TeamError::NotFound(_)) => (),
                            Err(e) => return Err(e),
                        }
                    }
                    Ok(text)
                })
                .await
                .map_err(|e| TeamError::Storage(e.to_string()))??
            };
            return Ok(serde_json::json!({"text":text}));
        }
        if let Some(mutation) = request.mutation {
            if let TeamAction::AcceptCandidate {
                versions,
                candidate_digest,
            } = &mutation.action
            {
                let view = self
                    .view(project, Some(session_id))?
                    .team
                    .filter(|t| {
                        t.lead.session_id == session_id
                            && !t.dissolved
                            && matches!(actor, TeamActor::User { .. })
                    })
                    .ok_or(TeamError::Denied("current supervisor required"))?;
                let host = inspection::host()?;
                host.verify_local_session(project, session_id).await?;
                let selection = inspection::Selection {
                    task_ids: versions.keys().cloned().collect(),
                    path: None,
                    offset: 0,
                };
                let page = inspection::inspect(&host, &view, &selection, None).await?;
                if page["candidateDigest"].as_str() != Some(candidate_digest.as_str()) {
                    return Err(TeamError::Conflict("candidate changed"));
                }
            }
            let seed = matches!(
                mutation.action,
                TeamAction::Activate { .. } | TeamAction::AddMember { .. }
            );
            let previous = if let TeamAction::EditMember { ref member_id, .. } = mutation.action {
                self.view(project, Some(session_id))?
                    .team
                    .and_then(|v| v.members.get(member_id).cloned())
            } else {
                None
            };
            let receipt = self
                .apply_scoped(project, actor, mutation, Some(session_id))
                .await?;
            let mut output =
                serde_json::to_value(receipt).map_err(|e| TeamError::Storage(e.to_string()))?;
            if seed || previous.is_some() {
                if let Err(e) = self.sync_documents(project, session_id, previous).await {
                    output["documentWarning"] = Value::String(e.to_string());
                }
            }
            return Ok(output);
        }
        if !matches!(actor, TeamActor::User { .. }) {
            return Err(TeamError::Denied(
                "team view requires an authenticated user",
            ));
        }
        let mut view = self.view(project, Some(session_id))?;
        if view.can_create_team && self.sessions_eligible(project, session_id).await.is_err() {
            view.can_create_team = false;
        }
        serde_json::to_value(view).map_err(|e| TeamError::Storage(e.to_string()))
    }
}

impl TeamService {
    // Member identity is already committed. A file conflict must not cause replay of that action.
    pub(super) async fn sync_documents(
        &self,
        project: &ProjectKey,
        session: &str,
        previous: Option<Member>,
    ) -> TeamResult<()> {
        let view = self
            .view(project, Some(session))?
            .team
            .filter(|t| t.lead.session_id == session && !t.dissolved)
            .ok_or(TeamError::Denied("current supervisor required"))?;
        let root = inspection::root(&view).await?;
        tokio::task::spawn_blocking(move || {
            if let Some(before) = previous {
                let after = view
                    .members
                    .get(&before.id)
                    .ok_or(TeamError::NotFound("edited member"))?;
                documents::sync_member(&root, &before, after)
            } else {
                documents::ensure(&root, &view)
            }
        })
        .await
        .map_err(|e| TeamError::Storage(e.to_string()))?
    }
}
