use super::{store::*, *};
use std::{
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub struct TeamService {
    pub(super) store: Store,
    sessions: Arc<dyn TeamSessionPort>,
    git: Option<Arc<dyn TeamGitPort>>,
    driver: tokio::sync::Mutex<()>,
    changes: Option<tokio::sync::mpsc::UnboundedSender<ProjectKey>>,
}

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn nonempty(value: &str) -> bool {
    !value.trim().is_empty()
}

impl State {
    pub(super) fn active(&self, project: &ProjectKey) -> Option<&TeamRecord> {
        self.teams
            .values()
            .find(|t| !t.view.dissolved && &t.view.project == project)
    }

    fn active_mut(&mut self, project: &ProjectKey) -> TeamResult<&mut TeamRecord> {
        self.teams
            .values_mut()
            .find(|t| !t.view.dissolved && &t.view.project == project)
            .ok_or(TeamError::NotFound("active team"))
    }

    // The first receipt referencing a task is its dispatch. A batch shares one
    // receipt revision; later reviews, retries and handoffs never change it.
    fn dispatch_revisions(&self, team: &TeamView) -> BTreeMap<&str, u64> {
        let mut revisions = BTreeMap::new();
        for receipt in self
            .receipts
            .values()
            .filter(|r| r.result.team_id == team.id)
        {
            let revision = receipt.result.revision;
            for id in receipt
                .result
                .object_id
                .iter()
                .chain(receipt.batch_object_ids.iter().flatten())
            {
                if team.tasks.contains_key(id) {
                    let first = revisions.entry(id.as_str()).or_insert(revision);
                    *first = (*first).min(revision);
                }
            }
        }
        revisions
    }

    fn receipt(
        &self,
        op: &str,
        request: &serde_json::Value,
    ) -> TeamResult<Option<MutationReceipt>> {
        self.match_receipt(op, |prior| prior == request)
    }

    fn match_receipt(
        &self,
        op: &str,
        matches: impl FnOnce(&serde_json::Value) -> bool,
    ) -> TeamResult<Option<MutationReceipt>> {
        let Some(prior) = self.receipts.get(op) else {
            return Ok(None);
        };
        if !matches(&prior.request) {
            return Err(TeamError::Conflict("operation ID already used"));
        }
        Ok(Some(prior.result.clone()))
    }
}

impl TeamRecord {
    fn check_model_target(&self, action: &TeamAction, expected: u64) -> TeamResult<()> {
        match action {
            TeamAction::Dispatch { spec }
                if self
                    .member_revisions
                    .get(&spec.member_id)
                    .is_some_and(|&revision| revision > expected) =>
            {
                Err(TeamError::Conflict("dispatch member changed"))
            }
            TeamAction::Review { task_id, .. }
                if self
                    .view
                    .tasks
                    .get(task_id)
                    .is_some_and(|task| task.changed_at > expected) =>
            {
                Err(TeamError::Conflict("review task changed"))
            }
            _ => Ok(()),
        }
    }

    fn enable_lead_notices(&mut self) {
        if !self.notice_enabled {
            self.lead_notices.extend(
                self.view
                    .tasks
                    .values()
                    .map(|task| (task.id.clone(), task.changed_at)),
            );
            self.notice_enabled = true;
        }
    }

    fn role(&self, id: &str) -> Option<SessionRole> {
        if let Some(former) = self.former.get(id) {
            Some(former.clone())
        } else if !self.view.dissolved && self.view.lead.session_id == id {
            Some(SessionRole::Lead(self.view.lead.clone()))
        } else {
            self.view
                .members
                .values()
                .find(|m| m.binding.session_id == id)
                .map(|m| {
                    if m.retired || self.view.dissolved {
                        SessionRole::Former {
                            member_id: Some(m.id.clone()),
                            successor_session_id: None,
                        }
                    } else {
                        SessionRole::Member {
                            member_id: m.id.clone(),
                            binding: m.binding.clone(),
                        }
                    }
                })
        }
    }
}

impl TeamService {
    /// `directory` is a private, stable data directory of the executing runtime,
    /// not a project checkout or a path supplied by a controller.
    pub fn open(
        directory: &Path,
        sessions: Arc<dyn TeamSessionPort>,
        git: Option<Arc<dyn TeamGitPort>>,
    ) -> TeamResult<Self> {
        if openbitfun_core_types::product_identity::product_id() != "jbots" {
            return Err(TeamError::Unavailable("JBots team runtime"));
        }
        Self::open_store(directory, sessions, git)
    }

    pub(super) fn open_store(
        directory: &Path,
        sessions: Arc<dyn TeamSessionPort>,
        git: Option<Arc<dyn TeamGitPort>>,
    ) -> TeamResult<Self> {
        Ok(Self {
            store: Store::open(directory)?,
            sessions,
            git,
            driver: Default::default(),
            changes: None,
        })
    }

    pub(super) fn with_host_ports(
        mut self,
        git: Option<Arc<dyn TeamGitPort>>,
        changes: tokio::sync::mpsc::UnboundedSender<ProjectKey>,
    ) -> Self {
        self.git = git;
        self.changes = Some(changes);
        self
    }

    fn changed(&self, project: &ProjectKey) {
        if let Some(changes) = &self.changes {
            let _ = changes.send(project.clone());
        }
    }

    pub(super) fn project_team(
        &self,
        owner: &str,
        workspace: &str,
    ) -> TeamResult<Option<(ProjectKey, TeamProjectLookup)>> {
        self.store.project_team(owner, workspace)
    }

    pub(super) fn active_lead(&self, project: &ProjectKey) -> TeamResult<Option<RoleBinding>> {
        self.store
            .read(|state| Ok(state.active(project).map(|team| team.view.lead.clone())))
    }

    /// Only call for a verified project/session; the host controls who may see
    /// tasks or resolve artifact references. `revision` is the snapshot cursor.
    pub fn view(
        &self,
        project: &ProjectKey,
        session_id: Option<&str>,
    ) -> TeamResult<TeamProjection> {
        self.store.read(|state| {
            let team = state.active(project);
            let role = session_id.and_then(|id| {
                state
                    .teams
                    .values()
                    .filter(|t| t.view.project.same_workspace(project))
                    .find_map(|t| t.role(id))
            });
            let member_rows = team.map_or_else(Vec::new, |record| {
                use TeamMemberState as Status;
                let dispatches = state.dispatch_revisions(&record.view);
                let mut status = BTreeMap::new();
                for task in record.view.tasks.values() {
                    let display = match task.state {
                        TaskState::Completed | TaskState::Cancelled => Status::Idle,
                        TaskState::Queued => Status::Queued,
                        TaskState::TechnicalReview => Status::TechnicalReview,
                        TaskState::AwaitingUser => Status::AwaitingUser,
                        TaskState::Blocked => Status::Blocked,
                        _ => Status::Working,
                    };
                    // A live execution wins even if another batch is queued. Otherwise
                    // only the latest dispatch per member counts, including terminal tasks.
                    let batch = dispatches
                        .get(task.id.as_str())
                        .copied()
                        .unwrap_or_default();
                    let rank = (display == Status::Working, batch, display);
                    let current = status.entry(&task.spec.member_id).or_insert(rank);
                    *current = (*current).max(rank);
                }
                record
                    .view
                    .members
                    .values()
                    .filter(|member| !member.retired)
                    .map(|member| TeamMemberRow {
                        state: if member.provisioning_error.is_some() {
                            TeamMemberState::Blocked
                        } else if member.ready {
                            status
                                .get(&member.id)
                                .map_or(Status::Idle, |(_, _, state)| *state)
                        } else {
                            TeamMemberState::Working
                        },
                        member: member.clone(),
                    })
                    .collect()
            });
            Ok(TeamProjection {
                can_create_team: session_id.is_some()
                    && role.is_none()
                    && !state.teams.values().any(|record| {
                        !record.view.dissolved && record.view.project.same_workspace(project)
                    }),
                can_add_member: matches!(&role, Some(SessionRole::Lead(_))),
                working: team.is_some_and(|record| {
                    record.view.tasks.values().any(|task| {
                        holds_execution(task.state)
                            || matches!(task.state, TaskState::Integrating | TaskState::Cleaning)
                    })
                }),
                member_rows,
                role,
                task_count: team.map_or(0, |t| {
                    t.view
                        .tasks
                        .values()
                        .filter(|task| task.state != TaskState::Cancelled)
                        .count()
                }),
                completed_task_count: team.map_or(0, |t| {
                    t.view
                        .tasks
                        .values()
                        .filter(|task| task.state == TaskState::Completed)
                        .count()
                }),
                pending_user_count: team.map_or(0, |t| {
                    t.view
                        .tasks
                        .values()
                        .filter(|task| task.state == TaskState::AwaitingUser)
                        .count()
                }),
                team: team.map(|t| t.view.clone()),
            })
        })
    }

    /// Use for catalog filtering, mode guards, ordinary submission guards and
    /// F01. Same-session `/handoff` inherits this binding without a write.
    pub fn session_role(&self, session_id: &str) -> TeamResult<Option<SessionRole>> {
        self.store
            .read(|state| Ok(state.teams.values().find_map(|t| t.role(session_id))))
    }

    pub(super) fn internal_session_ids(&self) -> TeamResult<std::collections::BTreeSet<String>> {
        self.store.read(|state| {
            let mut ids = std::collections::BTreeSet::new();
            for team in state.teams.values() {
                ids.extend(
                    team.view
                        .members
                        .values()
                        .map(|m| m.binding.session_id.clone()),
                );
                ids.extend(
                    team.former
                        .iter()
                        .filter(|(_, role)| role.is_internal())
                        .map(|(id, _)| id.clone()),
                );
            }
            Ok(ids)
        })
    }

    pub(super) fn model_team(
        &self,
        session_id: &str,
        wake_batch: Option<&str>,
    ) -> TeamResult<Option<(TeamView, SessionRole)>> {
        self.store.read(|state| {
            for team in state.teams.values().filter(|team| !team.view.dissolved) {
                let Some(role) = team.role(session_id) else {
                    continue;
                };
                if matches!(role, SessionRole::Former { .. }) {
                    continue;
                }
                let view = match (wake_batch, &role) {
                    (None, _) => team.view.clone(),
                    (Some(batch), SessionRole::Lead(lead)) => team.wake_view(batch, lead)?,
                    _ => return Err(TeamError::Denied("lead wake requires current supervisor")),
                };
                return Ok(Some((view, role)));
            }
            Ok(None)
        })
    }

    /// Startup recovery enumerates owned teams, not whichever project is open
    /// in a controller. The host must still recheck its ownership/capabilities.
    pub fn active_projects(&self) -> TeamResult<Vec<ProjectKey>> {
        self.store.read(|state| {
            Ok(state
                .teams
                .values()
                .filter(|record| !record.view.dissolved)
                .map(|record| record.view.project.clone())
                .collect())
        })
    }

    /// Cursor-based current task snapshots (not a per-progress event log).
    /// Resolve the lead at consumption time; a former lead cannot drain this
    /// inbox. When handing off to a new session, start from its team snapshot.
    pub fn lead_updates(
        &self,
        project: &ProjectKey,
        binding: &RoleBinding,
        after_revision: u64,
    ) -> TeamResult<(u64, Vec<TeamTask>)> {
        self.store.read(|state| {
            let team = &state
                .active(project)
                .ok_or(TeamError::NotFound("active team"))?
                .view;
            if &team.lead != binding {
                return Err(TeamError::Denied("current lead required"));
            }
            if after_revision > team.revision {
                return Err(TeamError::Conflict("task update cursor"));
            }
            let mut tasks: Vec<_> = team
                .tasks
                .values()
                .filter(|task| task.changed_at > after_revision)
                .cloned()
                .collect();
            tasks.sort_by_key(|task| task.changed_at);
            Ok((team.revision, tasks))
        })
    }

    /// Access an archived team's audit snapshot through the owning project.
    pub fn team_by_id(&self, project: &ProjectKey, team_id: &str) -> TeamResult<TeamView> {
        self.store.read(|state| {
            state
                .teams
                .get(team_id)
                .filter(|record| &record.view.project == project)
                .map(|record| record.view.clone())
                .ok_or(TeamError::NotFound("team"))
        })
    }

    pub async fn apply(
        &self,
        project: &ProjectKey,
        actor: &TeamActor,
        mutation: Mutation,
    ) -> TeamResult<MutationReceipt> {
        self.apply_scoped(project, actor, mutation, None).await
    }

    pub(super) async fn sessions_eligible(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<String> {
        let _admission = self.sessions.lock_idle_session(session_id)?;
        self.sessions.verify_activation(project, session_id).await
    }

    pub(super) async fn apply_scoped(
        &self,
        project: &ProjectKey,
        actor: &TeamActor,
        mutation: Mutation,
        command_session: Option<&str>,
    ) -> TeamResult<MutationReceipt> {
        self.apply_inner(project, actor, mutation, command_session, None)
            .await
    }

    pub(super) fn model_receipt(
        &self,
        project: &ProjectKey,
        actor: &TeamActor,
        operation_id: &str,
        request: &serde_json::Value,
    ) -> TeamResult<Option<MutationReceipt>> {
        let request = fingerprint(&("native_team_tool", project, actor, request))?;
        self.store
            .read(|state| state.receipt(operation_id, &request))
    }

    pub(super) async fn apply_model(
        &self,
        project: &ProjectKey,
        actor: &TeamActor,
        mutation: Mutation,
        request: &serde_json::Value,
    ) -> TeamResult<MutationReceipt> {
        if !matches!(
            (actor, &mutation.action),
            (
                TeamActor::Lead(_),
                TeamAction::AddMember { .. }
                    | TeamAction::AddMembers { .. }
                    | TeamAction::Dispatch { .. }
                    | TeamAction::Review { .. }
            ) | (TeamActor::Member { .. }, TeamAction::Report { .. })
        ) {
            return Err(TeamError::Denied("model team action"));
        }
        let request = fingerprint(&("native_team_tool", project, actor, request))?;
        self.apply_inner(project, actor, mutation, None, Some(request))
            .await
    }

    /// Native lead tool only. Compare the team identity and relevant objects,
    /// not the global cursor that advances for every background task update.
    pub(super) async fn apply_model_batch(
        &self,
        project: &ProjectKey,
        actor: &TeamActor,
        mutation: BatchMutation,
        request: &serde_json::Value,
    ) -> TeamResult<BatchMutationReceipt> {
        let op = &mutation.operation_id;
        validate_mutation_key(project, op)?;
        let actions: Vec<_> = match &mutation.action {
            TeamBatch::Dispatch(specs) => specs
                .iter()
                .map(|spec| TeamAction::Dispatch { spec: spec.clone() })
                .collect(),
            TeamBatch::Review(reviews) => {
                let mut seen = std::collections::BTreeSet::new();
                if reviews.iter().any(|item| !seen.insert(&item.task_id)) {
                    return Err(TeamError::Invalid("duplicate technical review task"));
                }
                reviews
                    .iter()
                    .map(|item| TeamAction::Review {
                        task_id: item.task_id.clone(),
                        version: item.version,
                        decision: item.decision.clone(),
                    })
                    .collect()
            }
        };
        if actions.is_empty() {
            return Err(TeamError::Invalid("at least one batch item required"));
        }
        let batch_request =
            fingerprint(&("native_team_batch", project, actor, &mutation, request))?;
        let legacy_request = fingerprint(&("native_team_tool", project, actor, request))?;
        let read_receipt = |state: &State| -> TeamResult<Option<BatchMutationReceipt>> {
            let view = &state
                .active(project)
                .ok_or(TeamError::NotFound("active team"))?
                .view;
            lead(view, actor)?;
            if view.id != mutation.expected_team_id {
                return Err(TeamError::Conflict("team ID"));
            }
            let Some(prior) = state.receipts.get(op) else {
                return Ok(None);
            };
            let object_ids = if prior.request == batch_request {
                prior.batch_object_ids.clone()
            } else if prior.request == legacy_request {
                // The old native single-item tools used the same operation ID
                // and raw request but persisted just one object ID.
                prior
                    .result
                    .object_id
                    .as_ref()
                    .and_then(|id| view.tasks.get(id))
                    .filter(|task| {
                        match (
                            actions.as_slice(),
                            request.get(1).and_then(serde_json::Value::as_str),
                        ) {
                            ([TeamAction::Dispatch { spec }], Some("dispatch_team_task")) => {
                                &task.spec == spec
                            }
                            (
                                [TeamAction::Review {
                                    task_id,
                                    version,
                                    decision,
                                }],
                                Some("review_team_task"),
                            ) => {
                                &task.id == task_id
                                    && task.deliveries.iter().any(|delivery| {
                                        delivery.version == *version
                                            && delivery.review.as_ref() == Some(decision)
                                    })
                            }
                            _ => false,
                        }
                    })
                    .map(|task| vec![task.id.clone()])
            } else {
                None
            };
            let object_ids = object_ids
                .filter(|ids| ids.len() == actions.len() && prior.result.team_id == view.id)
                .ok_or(TeamError::Conflict("operation ID already used"))?;
            Ok(Some(BatchMutationReceipt {
                team_id: prior.result.team_id.clone(),
                revision: prior.result.revision,
                object_ids,
            }))
        };
        if let Some(receipt) = self.store.read(&read_receipt)? {
            return Ok(receipt);
        }
        let supported: Vec<_> = actions
            .iter()
            .map(|action| self.supports_action(project, action))
            .collect();
        let (receipt, changed) = self.store.update(|state| {
            if let Some(receipt) = read_receipt(state)? {
                return Ok((receipt, false));
            }
            let record = state.active_mut(project)?;
            let expected = mutation.expected_revision;
            if expected == 0 || expected > record.view.revision {
                return Err(TeamError::Conflict("team revision"));
            }
            for action in &actions {
                record.check_model_target(action, expected)?;
            }
            if matches!(&mutation.action, TeamBatch::Dispatch(_)) {
                record.enable_lead_notices();
            }
            let view = &mut record.view;
            // Resolve references inside the same transaction as the dispatch. A
            // repeated requestRef is valid for independent tasks, never as an alias.
            let mut references = BTreeMap::new();
            for (index, action) in actions.iter().enumerate() {
                if let TeamAction::Dispatch { spec } = action {
                    references
                        .entry(spec.request_ref.clone())
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some(index));
                }
            }
            let mut object_ids: Vec<String> = Vec::with_capacity(actions.len());
            for (mut action, supported) in actions.iter().cloned().zip(supported) {
                if let TeamAction::Dispatch { spec } = &mut action {
                    for dependency in &mut spec.dependencies {
                        if let Some(alias) = dependency.strip_prefix('@') {
                            *dependency = references
                                .get(alias)
                                .copied()
                                .flatten()
                                .and_then(|index| object_ids.get(index))
                                .cloned()
                                .ok_or(TeamError::Invalid(
                                    "dependency must reference a unique earlier requestRef",
                                ))?;
                        }
                    }
                }
                // Allocate cursors in input order to keep queued tasks in dispatch
                // order. The whole range and receipt are committed together.
                let revision = view
                    .revision
                    .checked_add(1)
                    .ok_or(TeamError::Conflict("team revision overflow"))?;
                let object_id = apply_action(view, actor, &action, op, supported, revision)?
                    .ok_or(TeamError::Invalid("batch action must identify a task"))?;
                view.revision = revision;
                object_ids.push(object_id);
            }
            let receipt = BatchMutationReceipt {
                team_id: view.id.clone(),
                revision: view.revision,
                object_ids,
            };
            state.receipts.insert(
                op.clone(),
                SavedReceipt {
                    request: batch_request.clone(),
                    result: MutationReceipt {
                        team_id: receipt.team_id.clone(),
                        revision: receipt.revision,
                        object_id: None,
                    },
                    batch_object_ids: Some(receipt.object_ids.clone()),
                },
            );
            Ok((receipt, true))
        })?;
        if changed {
            self.changed(project);
        }
        Ok(receipt)
    }

    fn supports_action(&self, project: &ProjectKey, action: &TeamAction) -> bool {
        match action {
            TeamAction::Dispatch { spec } => {
                self.sessions.supports_task(project, spec.kind)
                    && (spec.kind != TaskKind::Code
                        || self.git.as_ref().is_some_and(|g| g.supports(project)))
            }
            _ => true,
        }
    }

    async fn apply_inner(
        &self,
        project: &ProjectKey,
        actor: &TeamActor,
        mutation: Mutation,
        command_session: Option<&str>,
        model_request: Option<serde_json::Value>,
    ) -> TeamResult<MutationReceipt> {
        let op = &mutation.operation_id;
        validate_mutation_key(project, op)?;
        if matches!((&mutation.action, command_session),
            (TeamAction::Activate { session_id }, Some(source)) if session_id != source)
        {
            return Err(TeamError::Denied("activate the authorized session only"));
        }
        // A member reports against its exact task ticket, not a model-supplied
        // team revision. Unrelated changes must not invalidate sealed evidence.
        let model_report =
            model_request.is_some() && matches!(&mutation.action, TeamAction::Report { .. });
        let typed_request = model_request.is_none();
        let model_task = !typed_request
            && matches!(
                &mutation.action,
                TeamAction::Dispatch { .. } | TeamAction::Review { .. }
            );
        let fingerprint = match (command_session, model_request) {
            (_, Some(request)) => request,
            (Some(source), None) => fingerprint(&(project, actor, &mutation, source))?,
            (None, None) => fingerprint(&(project, actor, &mutation))?,
        };
        let read_receipt = |state: &State| {
            state.match_receipt(op, |prior| {
                if prior == &fingerprint {
                    return true;
                }
                if !typed_request {
                    return false;
                }
                // A legacy typed receipt may have snake_case action fields.
                // Keep all other fingerprint components exact, including actor and source.
                let (Some(before), Some(now)) = (prior.as_array(), fingerprint.as_array()) else {
                    return false;
                };
                before.len() == now.len()
                    && before[..2] == now[..2]
                    && before[3..] == now[3..]
                    && serde_json::from_value::<Mutation>(before[2].clone())
                        .is_ok_and(|prior_mutation| prior_mutation == mutation)
            })
        };
        if let Some(receipt) = self.store.read(&read_receipt)? {
            return Ok(receipt);
        }
        let (_activation_fences, original_mode) =
            if let TeamAction::Activate { session_id } = &mutation.action {
                user(actor)?;
                let admission = self.sessions.lock_idle_session(session_id)?;
                let storage = self
                    .sessions
                    .lock_activation_storage(project, session_id)
                    .await?;
                let mode = self.sessions.verify_activation(project, session_id).await?;
                (Some((admission, storage)), Some(mode))
            } else {
                (None, None)
            };
        let supported = self.supports_action(project, &mutation.action);
        let (receipt, changed) = self.store.update(|state| {
            if let Some(receipt) = read_receipt(state)? {
                return Ok((receipt, false));
            }
            let receipt = if let (TeamAction::Activate { session_id }, Some(mode)) =
                (&mutation.action, original_mode)
            {
                if mutation.expected_revision != 0
                    || mutation.expected_team_id.is_some()
                    || state.teams.values().any(|team| {
                        !team.view.dissolved && team.view.project.same_workspace(project)
                    })
                    || state
                        .teams
                        .values()
                        .any(|team| team.role(session_id).is_some())
                {
                    return Err(TeamError::Conflict("project or session already bound"));
                }
                let team_id = id();
                let view = TeamView {
                    id: team_id.clone(),
                    project: project.clone(),
                    lead: RoleBinding {
                        session_id: session_id.clone(),
                        epoch: 1,
                    },
                    original_mode: mode,
                    revision: 1,
                    dissolved: false,
                    members: BTreeMap::new(),
                    tasks: BTreeMap::new(),
                };
                state.teams.insert(
                    team_id.clone(),
                    TeamRecord {
                        view,
                        former: Default::default(),
                        member_revisions: Default::default(),
                        lead_notices: Default::default(),
                        notice_enabled: false,
                        lead_wake: None,
                    },
                );
                MutationReceipt {
                    team_id,
                    revision: 1,
                    object_id: None,
                }
            } else {
                let record = state.active_mut(project)?;
                if matches!(actor, TeamActor::User { .. })
                    && command_session.is_some_and(|source| record.view.lead.session_id != source)
                {
                    return Err(TeamError::Denied("use the current lead session"));
                }
                if mutation.expected_team_id.as_deref() != Some(record.view.id.as_str())
                    || (!model_report
                        && !model_task
                        && record.view.revision != mutation.expected_revision)
                {
                    return Err(TeamError::Conflict("team ID or revision"));
                }
                if model_task {
                    lead(&record.view, actor)?;
                    let expected = mutation.expected_revision;
                    if expected == 0 || expected > record.view.revision {
                        return Err(TeamError::Conflict("team revision"));
                    }
                    record.check_model_target(&mutation.action, expected)?;
                    if matches!(&mutation.action, TeamAction::Dispatch { .. }) {
                        record.enable_lead_notices();
                    }
                }
                let view = &mut record.view;
                let revision = view.revision + 1;
                let object_id =
                    apply_action(view, actor, &mutation.action, op, supported, revision)?;
                if let TeamAction::EditMember { member_id, .. }
                | TeamAction::RemoveMember { member_id } = &mutation.action
                {
                    record.member_revisions.insert(member_id.clone(), revision);
                }
                if view.dissolved {
                    record.former.insert(
                        view.lead.session_id.clone(),
                        SessionRole::Former {
                            member_id: None,
                            successor_session_id: None,
                        },
                    );
                }
                view.revision = revision;
                MutationReceipt {
                    team_id: view.id.clone(),
                    revision,
                    object_id,
                }
            };
            state.receipts.insert(
                op.clone(),
                SavedReceipt {
                    request: fingerprint.clone(),
                    result: receipt.clone(),
                    batch_object_ids: None,
                },
            );
            Ok((receipt, true))
        })?;
        if changed {
            self.changed(project);
        }
        Ok(receipt)
    }

    /// F01 bridge for a successor with a different logical ID. The handoff
    /// owner must finish staging the successor before calling this method.
    /// The current same-session F01 must not call this method.
    pub async fn transfer_role(
        &self,
        project: &ProjectKey,
        source: &RoleBinding,
        target_session: &str,
        expected_revision: u64,
        operation_id: &str,
    ) -> TeamResult<MutationReceipt> {
        if !nonempty(operation_id)
            || operation_id.len() > 128
            || source.session_id == target_session
        {
            return Err(TeamError::Invalid("role transfer"));
        }
        let request = fingerprint(&(
            "transfer",
            project,
            source,
            target_session,
            expected_revision,
        ))?;
        if let Some(receipt) = self.store.read(|s| s.receipt(operation_id, &request))? {
            return Ok(receipt);
        }
        self.sessions
            .verify_session(project, target_session)
            .await?;
        let _source_admission = self.sessions.lock_idle_session(&source.session_id)?;
        let _target_admission = self.sessions.lock_idle_session(target_session)?;
        let receipt = self.store.update(|state| {
            if let Some(receipt) = state.receipt(operation_id, &request)? {
                return Ok(receipt);
            }
            if state
                .teams
                .values()
                .any(|team| team.role(target_session).is_some())
            {
                return Err(TeamError::Conflict("target session already bound"));
            }
            let record = state.active_mut(project)?;
            let view = &mut record.view;
            if view.revision != expected_revision {
                return Err(TeamError::Conflict("team revision"));
            }
            let successor = RoleBinding {
                session_id: target_session.to_owned(),
                epoch: source.epoch + 1,
            };
            let member_id = if view.lead == *source {
                if view
                    .tasks
                    .values()
                    .any(|t| t.state == TaskState::Integrating)
                    || view.members.values().any(|m| !m.ready && !m.retired)
                {
                    return Err(TeamError::Conflict(
                        "wait for integration or member provisioning",
                    ));
                }
                view.lead = successor;
                None
            } else {
                let member = view
                    .members
                    .values_mut()
                    .find(|m| m.binding == *source && m.ready && !m.retired)
                    .ok_or(TeamError::Denied("current role required"))?;
                if view
                    .tasks
                    .values()
                    .any(|t| t.spec.member_id == member.id && holds_execution(t.state))
                {
                    return Err(TeamError::Conflict("member attempt not yet settled"));
                }
                member.binding = successor;
                record
                    .member_revisions
                    .insert(member.id.clone(), view.revision + 1);
                Some(member.id.clone())
            };
            record.former.insert(
                source.session_id.clone(),
                SessionRole::Former {
                    member_id,
                    successor_session_id: Some(target_session.to_owned()),
                },
            );
            view.revision += 1;
            let receipt = MutationReceipt {
                team_id: view.id.clone(),
                revision: view.revision,
                object_id: Some(target_session.to_owned()),
            };
            state.receipts.insert(
                operation_id.to_owned(),
                SavedReceipt {
                    request,
                    result: receipt.clone(),
                    batch_object_ids: None,
                },
            );
            Ok(receipt)
        })?;
        self.changed(project);
        Ok(receipt)
    }

    /// Admission and tool execution must use this ticket, not message metadata
    /// by itself. Host fences must serialize the check with actual admission.
    pub fn execution(
        &self,
        project: &ProjectKey,
        binding: &RoleBinding,
        turn_id: &str,
    ) -> TeamResult<TaskExecution> {
        self.store.read(|state| {
            let team = &state
                .active(project)
                .ok_or(TeamError::NotFound("active team"))?
                .view;
            let task = team
                .tasks
                .values()
                .find(|t| {
                    t.turn_id.as_deref() == Some(turn_id)
                        && matches!(t.state, TaskState::Starting | TaskState::Running)
                })
                .ok_or(TeamError::Denied("active task ticket required"))?;
            if team.members[&task.spec.member_id].binding != *binding {
                return Err(TeamError::Denied("task member binding"));
            }
            if !dependencies_ready(team, task) {
                return Err(TeamError::Denied("task inputs have changed"));
            }
            Ok(execution(team, task))
        })
    }

    /// Only while holding the native admission fence, before registering a
    /// scope, after excluding any durable admission for this attempt.
    pub(super) fn block_unadmitted(
        &self,
        run: &TaskExecution,
        error: &TeamError,
    ) -> TeamResult<()> {
        self.store.update(|state| {
            let view = &mut state.active_mut(&run.project)?.view;
            let task = view.tasks.get_mut(&run.task.id).ok_or(TeamError::NotFound("task"))?;
            if view.id != run.team_id
                || task.state != TaskState::Starting
                || task.turn_id != run.task.turn_id
                || task.attempt != run.task.attempt
            {
                return Err(TeamError::Conflict("admission ticket changed"));
            }
            task.state = TaskState::Blocked;
            task.turn_id = None;
            task.note = Some(format!(
                "第 {} 次执行未投递：{error}。请核对返工意见、项目规则、前置成果和原工作树，修复后恢复或取消。",
                task.attempt
            ));
            task.effect_error = None;
            view.revision += 1;
            task.changed_at = view.revision;
            Ok(())
        })
    }

    /// After restoring the scheduler, reconcile these attempts against its
    /// durable turn receipts. Do not submit a Running attempt again, and do
    /// not settle it until its old admission and execution are quiescent.
    pub fn running_attempts(&self, project: &ProjectKey) -> TeamResult<Vec<TaskExecution>> {
        self.store.read(|state| {
            let team = &state
                .active(project)
                .ok_or(TeamError::NotFound("active team"))?
                .view;
            Ok(team
                .tasks
                .values()
                .filter(|task| task.state == TaskState::Running)
                .map(|task| execution(team, task))
                .collect())
        })
    }

    /// The native scheduler calls this for any settled turn that did not
    /// produce a structured report. Turn success alone is never a delivery.
    pub fn settle_unreported(
        &self,
        project: &ProjectKey,
        binding: &RoleBinding,
        turn_id: &str,
        reason: &str,
    ) -> TeamResult<bool> {
        if !nonempty(reason) {
            return Err(TeamError::Invalid("turn settlement reason"));
        }
        let changed = self.store.update(|state| {
            let Some(record) = state.active_mut(project).ok() else {
                return Ok(false);
            };
            let view = &mut record.view;
            let Some(task) = view.tasks.values_mut().find(|t| {
                t.turn_id.as_deref() == Some(turn_id)
                    && matches!(t.state, TaskState::Starting | TaskState::Running)
            }) else {
                return Ok(false);
            };
            if view.members[&task.spec.member_id].binding != *binding {
                return Err(TeamError::Denied("task member binding"));
            }
            task.note = Some(reason.to_owned());
            release(task, TaskState::Blocked);
            view.revision += 1;
            task.changed_at = view.revision;
            Ok(true)
        })?;
        if changed {
            self.changed(project);
        }
        Ok(changed)
    }

    /// Persist a reservation or run/reconcile one already-durable effect.
    /// Hosts call on startup, after mutations/turn settlement and when retrying
    /// provider recovery. No work is performed if there is no active team.
    pub async fn drive(&self, project: &ProjectKey) -> TeamResult<bool> {
        let _driver = self.driver.lock().await;
        let effect = self.store.update(|state| {
            let Ok(record) = state.active_mut(project) else {
                return Ok(None);
            };
            Ok(next_effect(&mut record.view))
        })?;
        let Some(effect) = effect else {
            return Ok(false);
        };
        match effect {
            Effect::Member {
                team_id,
                lead,
                member,
            } => {
                let result = self.sessions.ensure_member(project, &lead, &member).await;
                self.store.update(|state| {
                    let record = state.active_mut(project)?;
                    let view = &mut record.view;
                    if view.id != team_id {
                        return Err(TeamError::Conflict("team changed"));
                    }
                    let current = view
                        .members
                        .get_mut(&member.id)
                        .ok_or(TeamError::NotFound("member"))?;
                    current.ready = result.is_ok();
                    current.provisioning_error = result.as_ref().err().map(ToString::to_string);
                    view.revision += 1;
                    record.member_revisions.insert(member.id, view.revision);
                    Ok(())
                })?;
                result?;
            }
            Effect::Task(run) => {
                let result = self.run_effect(&run).await;
                self.store.update(|state| {
                    let view = &mut state.active_mut(project)?.view;
                    if view.id != run.team_id {
                        return Err(TeamError::Conflict("team changed"));
                    }
                    let task = view
                        .tasks
                        .get_mut(&run.task.id)
                        .ok_or(TeamError::NotFound("task"))?;
                    // A report/settlement or cancellation can arrive during start.
                    // It already durably revoked further admission for the ticket.
                    if task.state != run.task.state || task.attempt != run.task.attempt {
                        return Ok(());
                    }
                    match &result {
                        Ok(update) => {
                            match update {
                                EffectResult::Prepared(tree) => {
                                    task.worktree = Some(tree.clone());
                                    task.state = TaskState::Starting;
                                }
                                EffectResult::Started => task.state = TaskState::Running,
                                EffectResult::Released => {
                                    task.state = if task.state == TaskState::Cancelling {
                                        TaskState::Cancelled
                                    } else {
                                        task.release_to
                                            .take()
                                            .ok_or(TeamError::Invalid("missing release target"))?
                                    };
                                    task.turn_id = None;
                                }
                                EffectResult::Integrated(commit) => {
                                    task.commit = Some(commit.clone());
                                    task.state = TaskState::Cleaning;
                                }
                                EffectResult::Cleaned => task.state = TaskState::Completed,
                            }
                            task.effect_error = None;
                        }
                        Err(error) => task.effect_error = Some(error.to_string()),
                    }
                    view.revision += 1;
                    task.changed_at = view.revision;
                    Ok(())
                })?;
                result?;
            }
        }
        Ok(true)
    }

    fn git(&self, project: &ProjectKey) -> TeamResult<&dyn TeamGitPort> {
        self.git
            .as_deref()
            .filter(|g| g.supports(project))
            .ok_or(TeamError::Unavailable("managed team Git"))
    }

    async fn run_effect(&self, run: &TaskExecution) -> TeamResult<EffectResult> {
        let task = &run.task;
        let op = format!(
            "{}:{}:{}:{:?}",
            run.team_id, task.id, task.attempt, task.state
        );
        match task.state {
            TaskState::Preparing => {
                let tree = self.git(&run.project)?.prepare(&op, run).await?;
                if !nonempty(&tree.handle) || !nonempty(&tree.baseline_ref) {
                    return Err(TeamError::Invalid("worktree receipt"));
                }
                Ok(EffectResult::Prepared(tree))
            }
            TaskState::Starting => {
                if task.spec.kind == TaskKind::Code {
                    self.git(&run.project)?;
                }
                if !self.sessions.supports_task(&run.project, task.spec.kind) {
                    return Err(TeamError::Unavailable("isolated task execution"));
                }
                self.sessions.start(&op, run).await?;
                Ok(EffectResult::Started)
            }
            TaskState::Releasing | TaskState::Cancelling => {
                self.sessions
                    .release(&op, run, task.state == TaskState::Cancelling)
                    .await?;
                Ok(EffectResult::Released)
            }
            TaskState::Integrating => {
                let approval = task
                    .deliveries
                    .last()
                    .and_then(|d| d.approval.as_ref())
                    .ok_or(TeamError::Invalid("missing approval"))?;
                let commit = self
                    .git(&run.project)?
                    .integrate(&op, run, approval)
                    .await?;
                if commit.source_digest != approval.source_digest
                    || !nonempty(&commit.commit_id)
                    || !nonempty(&commit.parent_id)
                {
                    return Err(TeamError::Invalid(
                        "commit receipt does not match approved delivery",
                    ));
                }
                Ok(EffectResult::Integrated(commit))
            }
            TaskState::Cleaning => {
                let commit = task
                    .commit
                    .as_ref()
                    .ok_or(TeamError::Invalid("missing commit receipt"))?;
                self.git(&run.project)?.cleanup(&op, run, commit).await?;
                Ok(EffectResult::Cleaned)
            }
            _ => Err(TeamError::Invalid("task has no pending effect")),
        }
    }
}

fn validate_mutation_key(project: &ProjectKey, op: &str) -> TeamResult<()> {
    if !nonempty(op) || op.len() > 128 {
        return Err(TeamError::Invalid("operation ID"));
    }
    if [
        &project.owner_runtime_id,
        &project.canonical_workspace_id,
        &project.repo_identity,
    ]
    .iter()
    .any(|id| !nonempty(id))
    {
        return Err(TeamError::Invalid("canonical project identity"));
    }
    Ok(())
}

fn fingerprint(value: &impl Serialize) -> TeamResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| TeamError::Storage(e.to_string()))
}

fn user(actor: &TeamActor) -> TeamResult<&str> {
    match actor {
        TeamActor::User { actor_id } if nonempty(actor_id) => Ok(actor_id),
        _ => Err(TeamError::Denied("authenticated user required")),
    }
}

fn lead(view: &TeamView, actor: &TeamActor) -> TeamResult<()> {
    if matches!(actor, TeamActor::Lead(binding) if binding == &view.lead) {
        Ok(())
    } else {
        Err(TeamError::Denied("current lead required"))
    }
}

fn active_member(
    view: &TeamView,
    actor: &TeamActor,
    task_id: &str,
    attempt: u64,
) -> TeamResult<()> {
    let task = view.tasks.get(task_id).ok_or(TeamError::NotFound("task"))?;
    let member = &view.members[&task.spec.member_id];
    if !matches!(actor, TeamActor::Member { binding, turn_id } if &member.binding == binding && task.turn_id.as_ref() == Some(turn_id))
    {
        return Err(TeamError::Denied("current member turn required"));
    }
    if attempt != task.attempt || !matches!(task.state, TaskState::Starting | TaskState::Running) {
        return Err(TeamError::Conflict("task attempt not active"));
    }
    Ok(())
}

fn release(task: &mut TeamTask, to: TaskState) {
    task.state = TaskState::Releasing;
    task.release_to = Some(to);
}

fn draft_delivery(task: &TeamTask, evidence: &DeliveryEvidence) -> TeamResult<Delivery> {
    if !nonempty(&evidence.summary)
        || evidence.artifacts.iter().any(|v| !nonempty(v))
        || (!evidence.artifacts.is_empty()
            && !evidence.artifact_digest.as_deref().is_some_and(nonempty))
    {
        return Err(TeamError::Invalid("delivery evidence"));
    }
    if task.spec.kind == TaskKind::Code
        && (task.worktree.is_none()
            || !evidence.change_ref.as_deref().is_some_and(nonempty)
            || !evidence.source_digest.as_deref().is_some_and(nonempty))
    {
        return Err(TeamError::Invalid(
            "code delivery needs baseline, changes and source digest",
        ));
    }
    Ok(Delivery {
        version: task.deliveries.last().map_or(1, |d| d.version + 1),
        attempt: task.attempt,
        evidence: evidence.clone(),
        review: None,
        feedback: None,
        approval: None,
    })
}

fn checked_delivery(
    task: &mut TeamTask,
    state: TaskState,
    version: u64,
) -> TeamResult<&mut Delivery> {
    if task.state != state {
        return Err(TeamError::Conflict("task not in expected review state"));
    }
    task.deliveries
        .last_mut()
        .filter(|d| d.version == version)
        .ok_or(TeamError::Conflict("delivery version"))
}

fn terminal(state: TaskState) -> bool {
    matches!(state, TaskState::Completed | TaskState::Cancelled)
}

fn holds_execution(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Preparing
            | TaskState::Starting
            | TaskState::Running
            | TaskState::Releasing
            | TaskState::Cancelling
    )
}

fn add_members(view: &mut TeamView, members: &[MemberDraft]) -> TeamResult<Option<String>> {
    if members.is_empty() {
        return Err(TeamError::Invalid("at least one member required"));
    }
    let mut names: std::collections::BTreeSet<_> = view
        .members
        .values()
        .filter(|m| !m.retired)
        .map(|m| m.name.trim().to_lowercase())
        .collect();
    for member in members {
        member.validate()?;
        if !names.insert(member.name.trim().to_lowercase()) {
            return Err(TeamError::Conflict(
                "a Team member with that name already exists; refresh get_team_view",
            ));
        }
    }
    let mut single_id = None;
    for draft in members {
        let id = id();
        if members.len() == 1 {
            single_id = Some(id.clone());
        }
        let binding = RoleBinding {
            session_id: format!("jbots-team-member-{id}"),
            epoch: 1,
        };
        view.members.insert(
            id.clone(),
            Member {
                id,
                name: draft.name.trim().to_owned(),
                responsibility: draft.responsibility.trim().to_owned(),
                binding,
                ready: false,
                retired: false,
                provisioning_error: None,
            },
        );
    }
    Ok(single_id)
}

fn check_verification(view: &TeamView, current: &TeamTask) -> TeamResult<()> {
    if view.tasks.values().any(|t| {
        !terminal(t.state)
            && t.spec.dependencies.iter().any(|d| {
                d.split_once('@').is_some_and(|(id, v)| {
                    id == current.id.as_str()
                        && current
                            .deliveries
                            .last()
                            .is_some_and(|item| v.parse::<u64>() == Ok(item.version))
                })
            })
    }) {
        return Err(TeamError::Conflict("candidate verification is pending"));
    }
    Ok(())
}

fn apply_action(
    view: &mut TeamView,
    actor: &TeamActor,
    action: &TeamAction,
    op: &str,
    supported: bool,
    revision: u64,
) -> TeamResult<Option<String>> {
    let task_id =
        match action {
            TeamAction::Activate { .. } => return Err(TeamError::Invalid("activation")),
            TeamAction::AddMember {
                name,
                responsibility,
            } => {
                if matches!(actor, TeamActor::User { .. }) {
                    user(actor)?;
                } else {
                    lead(view, actor)?;
                }
                return add_members(
                    view,
                    &[MemberDraft {
                        name: name.clone(),
                        responsibility: responsibility.clone(),
                    }],
                );
            }
            TeamAction::AddMembers { members } => {
                lead(view, actor)?;
                return add_members(view, members);
            }
            TeamAction::EditMember {
                member_id,
                name,
                responsibility,
            } => {
                user(actor)?;
                let draft = MemberDraft {
                    name: name.clone(),
                    responsibility: responsibility.clone(),
                };
                draft.validate()?;
                let key = name.trim().to_lowercase();
                if view.members.values().any(|m| {
                    !m.retired && m.id != *member_id && m.name.trim().to_lowercase() == key
                }) {
                    return Err(TeamError::Conflict(
                        "a Team member with that name already exists",
                    ));
                }
                let member = view
                    .members
                    .get_mut(member_id)
                    .filter(|m| !m.retired && m.ready)
                    .ok_or(TeamError::NotFound("active member"))?;
                member.name = name.trim().into();
                member.responsibility = responsibility.trim().into();
                return Ok(Some(member_id.clone()));
            }
            TeamAction::RemoveMember { member_id } => {
                user(actor)?;
                if view
                    .tasks
                    .values()
                    .any(|t| t.spec.member_id == *member_id && !terminal(t.state))
                {
                    return Err(TeamError::Conflict("member has unfinished tasks"));
                }
                let member = view
                    .members
                    .get_mut(member_id)
                    .ok_or(TeamError::NotFound("member"))?;
                if !member.ready || member.retired {
                    return Err(TeamError::Conflict("member not available for removal"));
                }
                member.retired = true;
                return Ok(Some(member_id.clone()));
            }
            TeamAction::Dissolve => {
                user(actor)?;
                if view.tasks.values().any(|t| {
                    !terminal(t.state) || (t.state == TaskState::Cancelled && t.worktree.is_some())
                }) || view.members.values().any(|m| !m.ready && !m.retired)
                {
                    return Err(TeamError::Conflict(
                        "team has unresolved tasks, worktrees or provisioning",
                    ));
                }
                view.dissolved = true;
                return Ok(None);
            }
            TeamAction::Dispatch { spec } => {
                lead(view, actor)?;
                if !supported {
                    return Err(TeamError::Unavailable("task execution or Git capability"));
                }
                if !view
                    .members
                    .get(&spec.member_id)
                    .is_some_and(|m| m.ready && !m.retired)
                {
                    return Err(TeamError::Conflict("member not ready"));
                }
                let mut seen = std::collections::BTreeSet::new();
                if !nonempty(&spec.request_ref)
                    || !nonempty(&spec.objective)
                    || spec.dependencies.iter().any(|d| {
                        let id = d.split_once('@').map_or(d.as_str(), |(id, _)| id);
                        !seen.insert(id) || dependency(view, spec.kind, d).is_none()
                    })
                    || (spec.kind == TaskKind::Code && spec.scope.is_empty())
                    || spec.scope.iter().any(|s| !valid_scope(s))
                {
                    return Err(TeamError::Invalid(
                        "task request, dependencies or relative scope",
                    ));
                }
                let id = id();
                view.tasks.insert(
                    id.clone(),
                    TeamTask {
                        id: id.clone(),
                        spec: spec.clone(),
                        state: TaskState::Queued,
                        attempt: 0,
                        turn_id: None,
                        worktree: None,
                        deliveries: Vec::new(),
                        note: None,
                        commit: None,
                        effect_error: None,
                        changed_at: revision,
                        release_to: None,
                    },
                );
                return Ok(Some(id));
            }
            TeamAction::Report {
                task_id, attempt, ..
            } => {
                active_member(view, actor, task_id, *attempt)?;
                task_id
            }
            TeamAction::Review { task_id, .. } | TeamAction::Resume { task_id } => {
                lead(view, actor)?;
                task_id
            }
            TeamAction::AcceptCandidate {
                versions,
                candidate_digest,
            } => {
                user(actor)?;
                if versions.len() < 2
                    || candidate_digest.len() != 64
                    || !candidate_digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(TeamError::Invalid("candidate versions or digest"));
                }
                for (id, version) in versions {
                    let task = view.tasks.get(id).ok_or(TeamError::NotFound("task"))?;
                    if task.spec.kind != TaskKind::Code
                        || task.state != TaskState::AwaitingUser
                        || !dependencies_ready(view, task)
                        || !task.deliveries.last().is_some_and(|d| {
                            d.version == *version
                                && *version > 0
                                && d.attempt == task.attempt
                                && d.review.as_ref().is_some_and(|r| r.passed)
                                && d.evidence.source_digest.is_some()
                                && d.feedback.is_none()
                                && d.approval.is_none()
                        })
                    {
                        return Err(TeamError::Conflict("candidate input changed"));
                    }
                    check_verification(view, task)?;
                }
                // The typed request in SavedReceipt binds the entire input set and
                // digest. Do not create per-task approvals or schedule integration.
                return Ok(Some(candidate_digest.clone()));
            }
            TeamAction::Accept { task_id, .. } | TeamAction::Reject { task_id, .. } => {
                user(actor)?;
                task_id
            }
            TeamAction::Cancel { task_id, .. } => {
                if !matches!(actor, TeamActor::User { .. }) {
                    lead(view, actor)?;
                } else {
                    user(actor)?;
                }
                task_id
            }
        };
    let current = view.tasks.get(task_id).ok_or(TeamError::NotFound("task"))?;
    if !matches!(action, TeamAction::Cancel { .. }) && !dependencies_ready(view, current) {
        return Err(TeamError::Conflict(
            "task inputs are not current; cancel and dispatch with current dependencies",
        ));
    }
    if matches!(action, TeamAction::Accept { .. }) {
        check_verification(view, current)?;
    }
    let task = view
        .tasks
        .get_mut(task_id)
        .ok_or(TeamError::NotFound("task"))?;
    match action {
        TeamAction::Report { report, .. } => match report {
            TaskReport::Progress(note) => {
                require_note(note)?;
                task.note = Some(note.clone());
            }
            TaskReport::Blocked(note) => {
                require_note(note)?;
                task.note = Some(note.clone());
                release(task, TaskState::Blocked);
            }
            TaskReport::Delivery(evidence) => {
                task.deliveries.push(draft_delivery(task, evidence)?);
                release(task, TaskState::TechnicalReview);
            }
        },
        TeamAction::Review {
            version, decision, ..
        } => {
            require_note(&decision.note)?;
            checked_delivery(task, TaskState::TechnicalReview, *version)?.review =
                Some(decision.clone());
            task.note = Some(decision.note.clone());
            task.state = if !decision.passed {
                rework_state(task)
            } else if task.spec.kind == TaskKind::Analysis {
                TaskState::Completed
            } else {
                TaskState::AwaitingUser
            };
        }
        TeamAction::Accept {
            version,
            source_digest,
            artifact_digest,
            ..
        } => {
            let delivery = checked_delivery(task, TaskState::AwaitingUser, *version)?;
            if delivery.evidence.source_digest.as_ref() != Some(source_digest)
                || &delivery.evidence.artifact_digest != artifact_digest
            {
                return Err(TeamError::Conflict("approval evidence changed"));
            }
            delivery.approval = Some(Approval {
                id: op.to_owned(),
                actor_id: user(actor)?.to_owned(),
                version: *version,
                source_digest: source_digest.clone(),
                artifact_digest: artifact_digest.clone(),
                approved_at_unix_seconds: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| TeamError::Invalid("system clock"))?
                    .as_secs(),
            });
            task.state = TaskState::Integrating;
        }
        TeamAction::Reject {
            version, feedback, ..
        } => {
            require_note(feedback)?;
            checked_delivery(task, TaskState::AwaitingUser, *version)?.feedback =
                Some(feedback.clone());
            task.note = Some(feedback.clone());
            task.state = rework_state(task);
        }
        TeamAction::Resume { .. } => {
            if task.state != TaskState::Blocked {
                return Err(TeamError::Conflict("task not blocked"));
            }
            task.state = TaskState::Queued;
        }
        TeamAction::Cancel { reason, .. } => {
            require_note(reason)?;
            task.state = match task.state {
                TaskState::Starting | TaskState::Running | TaskState::Releasing => {
                    TaskState::Cancelling
                }
                TaskState::Queued
                | TaskState::TechnicalReview
                | TaskState::AwaitingUser
                | TaskState::Blocked => TaskState::Cancelled,
                _ => {
                    return Err(TeamError::Conflict(
                        "task cannot be cancelled at this checkpoint",
                    ))
                }
            };
            task.note = Some(reason.clone());
            task.release_to = None;
            if task.state == TaskState::Cancelled {
                task.turn_id = None;
            }
        }
        _ => unreachable!("non-task actions returned above"),
    }
    task.changed_at = revision;
    if matches!(
        action,
        TeamAction::Reject { .. } | TeamAction::Cancel { .. }
    ) || matches!(action,TeamAction::Review {decision,..} if !decision.passed)
    {
        invalidate_dependencies(view, revision);
    }
    Ok(Some(task_id.clone()))
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn rework_state(task: &mut TeamTask) -> TaskState {
    // Detect an unresolved issue + unchanged work, not a retry count. A new
    // verification, changed source or revised requirement can make progress.
    let [.., before, now] = task.deliveries.as_slice() else {
        return TaskState::Queued;
    };
    let rejection = |d: &Delivery| {
        d.feedback
            .as_ref()
            .map(|f| ("user", normalized(f)))
            .or_else(|| {
                d.review
                    .as_ref()
                    .filter(|r| !r.passed)
                    .map(|r| ("lead", normalized(&r.note)))
            })
    };
    let old = &before.evidence;
    let new = &now.evidence;
    let checks = |e: &DeliveryEvidence| {
        e.checks
            .iter()
            .map(|c| normalized(c))
            .collect::<std::collections::BTreeSet<_>>()
    };
    if rejection(before).is_some()
        && rejection(before) == rejection(now)
        && normalized(&old.summary) == normalized(&new.summary)
        && old.source_digest == new.source_digest
        && old.artifact_digest == new.artifact_digest
        && old.artifacts == new.artifacts
        && checks(old) == checks(new)
    {
        task.note = Some(format!("返工暂停：v{} 与 v{} 的成果、验证及退回要求未改变。请核实要求、补充证据或调整分工。\n{}", before.version, now.version, task.note.as_deref().unwrap_or_default()));
        TaskState::Blocked
    } else {
        TaskState::Queued
    }
}

// Plain ids keep the original completion gate. Analysis may explicitly pin
// a sealed code version (id@version) to validate it *before* user acceptance.
// Edges always reference earlier tasks, so a new edge cannot form a cycle.
fn dependency(view: &TeamView, kind: TaskKind, key: &str) -> Option<bool> {
    let Some((id, version)) = key.split_once('@') else {
        let t = view.tasks.get(key)?;
        if matches!(t.state, TaskState::Cancelled | TaskState::Cancelling) {
            return None;
        }
        // A completed verification remains provisional until its code inputs
        // are final. Do not transitively turn a read-only pin into write access.
        return Some(
            t.state == TaskState::Completed
                && t.spec.dependencies.iter().all(|d| {
                    d.split_once('@').is_none_or(|(id, _)| {
                        view.tasks
                            .get(id)
                            .is_some_and(|p| p.state == TaskState::Completed)
                    })
                }),
        );
    };
    let t = view.tasks.get(id)?;
    let n = version.parse::<u64>().ok().filter(|v| *v > 0)?;
    if version != n.to_string() {
        return None;
    }
    let version = n;
    if kind != TaskKind::Analysis
        || t.spec.kind != TaskKind::Code
        || matches!(t.state, TaskState::Cancelled | TaskState::Cancelling)
    {
        return None;
    }
    let latest = t.deliveries.last();
    // Allow a lead to pre-authorize verification of the next delivery.
    if version == latest.map_or(1, |d| d.version.saturating_add(1))
        && matches!(
            t.state,
            TaskState::Queued
                | TaskState::Preparing
                | TaskState::Starting
                | TaskState::Running
                | TaskState::Blocked
        )
    {
        return Some(false);
    }
    let d = latest.filter(|d| {
        d.version == version
            && d.attempt == t.attempt
            && d.feedback.is_none()
            && d.evidence.source_digest.is_some()
            && !d.review.as_ref().is_some_and(|r| !r.passed)
    })?;
    Some(
        matches!(t.state, TaskState::AwaitingUser | TaskState::Completed)
            && d.review.as_ref().is_some_and(|r| r.passed),
    )
}

fn dependencies_ready(view: &TeamView, task: &TeamTask) -> bool {
    task.spec
        .dependencies
        .iter()
        .all(|d| dependency(view, task.spec.kind, d) == Some(true))
}

fn invalidate_dependencies(view: &mut TeamView, revision: u64) {
    // A cancelled prerequisite also invalidates descendants of its pending
    // validators. A normal (resumable) block alone must not poison that chain.
    let mut dependents = BTreeMap::<&str, Vec<&str>>::new();
    let mut stale = BTreeMap::new();
    let mut pending = Vec::new();
    for t in view.tasks.values() {
        if matches!(t.state, TaskState::Cancelled | TaskState::Cancelling) {
            continue;
        }
        for key in &t.spec.dependencies {
            let id = key.split_once('@').map_or(key.as_str(), |(id, _)| id);
            dependents.entry(id).or_default().push(&t.id);
            if dependency(view, t.spec.kind, key).is_none()
                && stale.insert(t.id.clone(), key.clone()).is_none()
            {
                pending.push(t.id.as_str());
            }
        }
    }
    while let Some(id) = pending.pop() {
        if let Some(children) = dependents.remove(id) {
            for child in children {
                if !stale.contains_key(child) {
                    stale.insert(child.to_owned(), id.to_owned());
                    pending.push(child);
                }
            }
        }
    }
    for (id, key) in stale {
        let Some(task) = view.tasks.get_mut(&id) else {
            continue;
        };
        if task.state == TaskState::Blocked {
            continue;
        }
        task.note = Some(format!(
            "前置任务 {key} 已取消、退回或过期。请取消本任务并按新版本派发。"
        ));
        task.changed_at = revision;
        match task.state {
            TaskState::Starting | TaskState::Running => task.state = TaskState::Cancelling,
            TaskState::Releasing => task.release_to = Some(TaskState::Blocked),
            _ => task.state = TaskState::Blocked,
        }
    }
}

fn require_note(note: &str) -> TeamResult<()> {
    if !nonempty(note) {
        Err(TeamError::Invalid("reason or evidence required"))
    } else {
        Ok(())
    }
}

fn valid_scope(scope: &str) -> bool {
    scope.split('/').all(|p| {
        nonempty(p)
            && p != "."
            && p != ".."
            && !p.eq_ignore_ascii_case(".git")
            && !p.eq_ignore_ascii_case(".jbots")
            && !p.ends_with(['.', ' '])
            && !p.contains(['\\', ':'])
            && !p.chars().any(char::is_control)
    })
}

fn overlaps(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a == b
        || a.strip_prefix(&b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(&a).is_some_and(|rest| rest.starts_with('/'))
}

fn runnable(view: &TeamView, candidate: &TeamTask) -> bool {
    candidate.state == TaskState::Queued
        && dependencies_ready(view, candidate)
        && !view.tasks.values().any(|other| {
            other.id != candidate.id
                && !terminal(other.state)
                && ((other.spec.member_id == candidate.spec.member_id
                    && holds_execution(other.state))
                    || (candidate.spec.kind == TaskKind::Code
                        && other.spec.kind == TaskKind::Code
                        && (other.state != TaskState::Queued
                            || (other.worktree.is_some() && candidate.worktree.is_none()))
                        && (other.worktree.is_some() || holds_execution(other.state))
                        && candidate
                            .spec
                            .scope
                            .iter()
                            .any(|a| other.spec.scope.iter().any(|b| overlaps(a, b)))))
        })
}

fn execution(view: &TeamView, task: &TeamTask) -> TaskExecution {
    TaskExecution {
        project: view.project.clone(),
        team_id: view.id.clone(),
        lead: view.lead.clone(),
        member: view.members[&task.spec.member_id].binding.clone(),
        task: task.clone(),
    }
}

enum Effect {
    Member {
        team_id: String,
        lead: RoleBinding,
        member: Member,
    },
    Task(TaskExecution),
}

enum EffectResult {
    Prepared(WorktreeRef),
    Started,
    Released,
    Integrated(CommitReceipt),
    Cleaned,
}

fn next_effect(view: &mut TeamView) -> Option<Effect> {
    let pending = view.members.values().filter(|m| !m.ready && !m.retired);
    if let Some(member) = pending.clone().find(|m| m.provisioning_error.is_none()) {
        return Some(Effect::Member {
            team_id: view.id.clone(),
            lead: view.lead.clone(),
            member: member.clone(),
        });
    }
    let key = view
        .tasks
        .values()
        .filter(|t| {
            matches!(
                t.state,
                TaskState::Preparing
                    | TaskState::Starting
                    | TaskState::Releasing
                    | TaskState::Cancelling
                    | TaskState::Integrating
                    | TaskState::Cleaning
            ) || runnable(view, t)
        })
        .min_by_key(|t| (t.effect_error.is_some(), t.changed_at))
        .map(|t| t.id.clone());
    if let Some(key) = key {
        let task = view.tasks.get_mut(&key)?;
        if task.state == TaskState::Queued {
            view.revision += 1;
            task.changed_at = view.revision;
            task.attempt += 1;
            task.turn_id = Some(format!("jbots_team_{}_{}", task.id, task.attempt));
            task.effect_error = None;
            task.state = if task.spec.kind == TaskKind::Code && task.worktree.is_none() {
                TaskState::Preparing
            } else {
                TaskState::Starting
            };
        }
        return Some(Effect::Task(execution(view, &view.tasks[&key])));
    }
    pending.into_iter().next().map(|member| Effect::Member {
        team_id: view.id.clone(),
        lead: view.lead.clone(),
        member: member.clone(),
    })
}
