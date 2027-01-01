use super::{turns::NativeTurns, *};
use crate::agentic::coordination::{ConversationCoordinator, DialogScheduler};
use openbitfun_events::EventEmitter;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

const RETRY_DELAY: Duration = Duration::from_secs(15);
const EFFECT_BATCH: usize = 16;

/// Authority supplied by the authenticated desktop/CLI command boundary.
/// Implementations must resolve the canonical project from owned workspace and
/// repository records and authorize this user for the session on every call.
/// Do not derive the actor from the session creator, a model, or request JSON.
#[async_trait]
pub trait TeamHostAuthority: Send + Sync {
    async fn authorize_user(&self, session_id: &str) -> TeamResult<TeamUserScope>;
}

pub struct TeamUserScope {
    pub project: ProjectKey,
    pub actor_id: String,
}

/// Retain one handle for the lifetime of the executing runtime. Controllers
/// must not mount a separate store for a peer-owned session.
pub struct TeamHost {
    coordinator: Arc<ConversationCoordinator>,
    scheduler: Arc<DialogScheduler>,
    sessions: Arc<CoordinatorTeamSessions>,
    authority: Arc<dyn TeamHostAuthority>,
    service: Arc<TeamService>,
    #[cfg(feature = "git")]
    git: Option<Arc<NativeGit>>,
    owner_runtime_id: String,
    worker: JoinHandle<()>,
}

impl TeamHost {
    /// Used by trusted Team tools and exact-round settlement callbacks. Service
    /// mutations and settlement already wake the worker after a durable write.
    pub fn service(&self) -> &TeamService {
        &self.service
    }

    /// The same instance used by durable Team effects. Register verified
    /// local checkouts with their real exclusive leases on every startup.
    /// Until registered, code effects fail closed and are retried by the worker.
    #[cfg(feature = "git")]
    pub fn git(&self) -> TeamResult<&NativeGit> {
        self.git
            .as_deref()
            .ok_or(TeamError::Unavailable("Team Git runtime"))
    }

    pub(super) fn owner_runtime_id(&self) -> &str {
        &self.owner_runtime_id
    }

    pub(super) async fn verify_local_session(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<()> {
        if project.owner_runtime_id != self.owner_runtime_id {
            return Err(TeamError::Denied("current native Team owner required"));
        }
        self.sessions.verify_binding(project, session_id).await
    }
}

impl Drop for TeamHost {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

// Team tools and guards have no host argument. Never select between several
// stores implicitly: only one team execution host may be mounted per process.
static HOST: OnceLock<Mutex<Weak<TeamHost>>> = OnceLock::new();

fn mounted_host() -> Option<Arc<TeamHost>> {
    HOST.get()?.lock().ok()?.upgrade()
}

pub(crate) fn active_service() -> Option<Arc<TeamService>> {
    mounted_host().map(|host| host.service.clone())
}

/// Mount after workspace/session ownership and scheduler recovery are ready.
/// `owner_runtime_id` and `private_dir` are stable execution-node settings, not
/// request fields. The caller keeps the returned handle and provides its own
/// OBP emitter and authenticated authority. Must be called within Tokio.
pub fn wire(
    coordinator: Arc<ConversationCoordinator>,
    scheduler: Arc<DialogScheduler>,
    owner_runtime_id: String,
    private_dir: &Path,
    authority: Arc<dyn TeamHostAuthority>,
    emitter: Arc<dyn EventEmitter>,
) -> TeamResult<Arc<TeamHost>> {
    if openbitfun_core_types::product_identity::product_id() != "jbots" {
        return Err(TeamError::Unavailable("JBots team runtime"));
    }
    if owner_runtime_id.trim().is_empty() || !private_dir.is_absolute() {
        return Err(TeamError::Invalid("team runtime identity or storage"));
    }
    let runtime = tokio::runtime::Handle::try_current()
        .map_err(|_| TeamError::Unavailable("team runtime executor"))?;
    let mut mounted = HOST
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| TeamError::Unavailable("team host registry"))?;
    if mounted.strong_count() != 0 {
        return Err(TeamError::Conflict("team runtime already wired"));
    }
    let turns = Arc::new(NativeTurns::new(coordinator.clone(), scheduler.clone()));
    let sessions = Arc::new(CoordinatorTeamSessions::new(
        coordinator.clone(),
        scheduler.clone(),
        turns.clone(),
    ));
    let service = TeamService::open(private_dir, sessions.clone(), None)?;
    #[cfg(feature = "git")]
    let git = match NativeGit::open(private_dir) {
        Ok(git) => Some(Arc::new(git)),
        Err(error) => {
            log::warn!("Team Git runtime unavailable; code operations disabled: {error}");
            None
        }
    };
    #[cfg(feature = "git")]
    let git_port = git.clone().map(|git| git as Arc<dyn TeamGitPort>);
    #[cfg(not(feature = "git"))]
    let git_port = None;
    let (changed, changes) = mpsc::unbounded_channel();
    let service = Arc::new(service.with_host_ports(git_port, changed));
    let startup = service
        .active_projects()?
        .into_iter()
        .filter(|project| project.owner_runtime_id == owner_runtime_id)
        .map(|project| (project, true))
        .collect();
    guard::mount(
        &coordinator.get_session_manager().persistence_manager(),
        &service,
        TeamService::internal_session_ids,
    )
    .map_err(|error| TeamError::Adapter(error.to_string()))?;
    let (started, registered) = oneshot::channel();
    let worker = run_worker(
        service.clone(),
        sessions.clone(),
        turns,
        emitter,
        changes,
        startup,
        owner_runtime_id.clone(),
    );
    let worker = runtime.spawn(async move {
        if registered.await.is_ok() {
            worker.await;
        }
    });
    let host = Arc::new(TeamHost {
        coordinator,
        scheduler,
        sessions,
        authority,
        service,
        #[cfg(feature = "git")]
        git,
        owner_runtime_id,
        worker,
    });
    *mounted = Arc::downgrade(&host);
    drop(mounted);
    let _ = started.send(());
    Ok(host)
}

pub fn team_host_on(
    coordinator: &Arc<ConversationCoordinator>,
    scheduler: &Arc<DialogScheduler>,
) -> TeamResult<Arc<TeamHost>> {
    mounted_host()
        .filter(|host| {
            Arc::ptr_eq(&host.coordinator, coordinator) && Arc::ptr_eq(&host.scheduler, scheduler)
        })
        .ok_or(TeamError::Unavailable(
            "unsupported_in_native_host: team runtime is not wired",
        ))
}

/// Shared desktop/CLI entry point. Call only from an authenticated user route;
/// `TeamHostAuthority` must reject bot, tool and unauthorized peer callers.
pub async fn team_command_on(
    coordinator: &Arc<ConversationCoordinator>,
    scheduler: &Arc<DialogScheduler>,
    session_id: &str,
    request: Value,
) -> Result<Value, String> {
    openbitfun_core_types::validate_session_id(session_id)
        .map_err(|_| TeamError::Invalid("session ID").to_string())?;
    let host = team_host_on(coordinator, scheduler).map_err(|error| error.to_string())?;
    let scope = host
        .authority
        .authorize_user(session_id)
        .await
        .map_err(|error| error.to_string())?;
    if scope.project.owner_runtime_id != host.owner_runtime_id
        || scope.actor_id.trim().is_empty()
        || scope.project.canonical_workspace_id.trim().is_empty()
        || scope.project.repo_identity.trim().is_empty()
    {
        return Err(TeamError::Denied("verified runtime, project and user required").to_string());
    }
    host.sessions
        .verify_binding(&scope.project, session_id)
        .await
        .map_err(|error| error.to_string())?;
    with_user_team_command_context(
        host.service.clone(),
        scope.project,
        session_id.to_owned(),
        scope.actor_id,
        team_command(session_id, request),
    )
    .await
}

async fn invalidate(emitter: &dyn EventEmitter) {
    // Only an invalidation signal; clients re-read through the authorized
    // command and never receive another project's data on the event stream.
    if let Err(error) = emitter.emit("jbots://team-changed", json!({})).await {
        log::warn!("Team view invalidation failed: {error}");
    }
}

async fn run_worker(
    service: Arc<TeamService>,
    sessions: Arc<CoordinatorTeamSessions>,
    turns: Arc<NativeTurns>,
    emitter: Arc<dyn EventEmitter>,
    mut changes: mpsc::UnboundedReceiver<ProjectKey>,
    mut pending: BTreeMap<ProjectKey, bool>,
    owner_runtime_id: String,
) {
    let mut retry = BTreeMap::new();
    let mut next_retry = tokio::time::Instant::now() + RETRY_DELAY;
    loop {
        if pending.is_empty() {
            tokio::select! {
                change = changes.recv() => match change {
                    Some(project) => { pending.insert(project, false); }
                    None => return,
                },
                _ = tokio::time::sleep_until(next_retry), if !retry.is_empty() => {
                    pending = std::mem::take(&mut retry);
                    next_retry = tokio::time::Instant::now() + RETRY_DELAY;
                }
            }
        }
        for _ in 0..EFFECT_BATCH {
            let Ok(project) = changes.try_recv() else {
                break;
            };
            pending.entry(project).or_insert(false);
        }
        if tokio::time::Instant::now() >= next_retry {
            for (project, recover) in std::mem::take(&mut retry) {
                *pending.entry(project).or_default() |= recover;
            }
            next_retry = tokio::time::Instant::now() + RETRY_DELAY;
        }
        pending.retain(|project, _| project.owner_runtime_id == owner_runtime_id);
        if pending.is_empty() {
            continue;
        }
        // Emit before driving, so a durable mutation is visible even if the
        // first provider call is slow. Batched for multi-operation refreshes.
        invalidate(emitter.as_ref()).await;
        for (project, mut recover) in std::mem::take(&mut pending) {
            recover |= retry.remove(&project).unwrap_or(false);
            let result = drive_project(
                &service,
                &sessions,
                emitter.as_ref(),
                &project,
                &mut recover,
            )
            .await;
            match result {
                Ok(true) => {
                    pending.insert(project, recover);
                }
                Ok(false) => match notify_lead(&service, &turns, &project).await {
                    Ok(true) => {
                        retry.insert(project, recover);
                    }
                    Ok(false) => (),
                    Err(error) => {
                        log::warn!("Team notification deferred: {error}");
                        retry.insert(project, recover);
                    }
                },
                Err(error) => {
                    log::warn!("Team recovery or effect failed; will retry: {error}");
                    retry.insert(project, recover);
                }
            }
        }
        tokio::task::yield_now().await;
    }
}

async fn drive_project(
    service: &TeamService,
    sessions: &CoordinatorTeamSessions,
    emitter: &dyn EventEmitter,
    project: &ProjectKey,
    recover: &mut bool,
) -> TeamResult<bool> {
    let Some(lead) = service.active_lead(project)? else {
        return Ok(false);
    };
    sessions.prepare_project(project, &lead.session_id).await?;
    let mut recovery_error = None;
    if *recover {
        for execution in service.running_attempts(project)? {
            match sessions.recover_running(&execution).await {
                Ok(RunningTurnRecovery::Live) => (),
                Ok(RunningTurnRecovery::Interrupted) => {
                    let turn_id = execution
                        .task
                        .turn_id
                        .as_deref()
                        .ok_or(TeamError::Invalid("running task turn ID"))?;
                    service.settle_unreported(
                        project,
                        &execution.member,
                        turn_id,
                        "Member turn was interrupted before a structured report was recorded.",
                    )?;
                }
                Err(error) => {
                    recovery_error = Some(error);
                }
            }
        }
        *recover = recovery_error.is_some();
    }
    for _ in 0..EFFECT_BATCH {
        let result = service.drive(project).await;
        if !matches!(&result, Ok(false)) {
            // Also surface a provider failure recorded in the task state.
            invalidate(emitter).await;
        }
        if !result? {
            return recovery_error.map_or(Ok(false), Err);
        }
    }
    Ok(true)
}

// The Team snapshot is the outbox. Never copy member-supplied instructions into
// the wake prompt. The lead must fetch the current, authorized projection.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct LeadWake {
    pub(super) id: String,
    pub(super) lead: RoleBinding,
    pub(super) revisions: BTreeMap<String, u64>,
}

impl store::TeamRecord {
    // A wake scopes the delivery evidence, not the roster. Never infer member
    // availability from the subset of people reporting in this batch.
    pub(super) fn wake_view(&self, batch: &str, lead: &RoleBinding) -> TeamResult<TeamView> {
        let wake = self
            .lead_wake
            .as_ref()
            .filter(|w| {
                !self.view.dissolved && w.id == batch && &w.lead == lead && w.lead == self.view.lead
            })
            .ok_or(TeamError::Denied("inactive review batch"))?;
        let mut view = self.view.clone();
        view.tasks
            .retain(|id, task| wake.revisions.get(id) == Some(&task.changed_at));
        view.members.retain(|_, member| !member.retired);
        Ok(view)
    }
}

impl TeamService {
    // A higher-priority user turn may have already handled the entire batch.
    pub(crate) fn has_pending_wake(&self, session: &str, batch: &str) -> TeamResult<bool> {
        Ok(self
            .model_team(session, Some(batch))?
            .is_some_and(|(team, _)| !team.tasks.is_empty()))
    }
}

// Candidate checks pin an exact delivery (taskId@version). A queued check
// for a different version must not grant priority to this review.
fn prerequisite<'a>(view: &'a TeamView, key: &str) -> Option<&'a TeamTask> {
    if let Some((id, version)) = key.split_once('@') {
        let task = view.tasks.get(id)?;
        let delivery = task.deliveries.last()?;
        return (delivery.version == version.parse::<u64>().ok()? && delivery.attempt == task.attempt)
            .then_some(task);
    }
    view.tasks.get(key)
}

// Use the same member status as the supervisor UI. Project only the IDs of
// existing continuations; neither report text nor a wake can grant new work.
fn wake_summary(projection: TeamProjection, wake: &LeadWake) -> TeamResult<Value> {
    let team = projection
        .team
        .filter(|view| !view.dissolved && view.lead == wake.lead)
        .ok_or(TeamError::Denied("inactive review supervisor"))?;
    let roster = projection
        .member_rows
        .iter()
        .map(|row| {
            json!({
                "memberId": row.member.id,
                "state": row.state,
                "ready": row.member.ready,
                "provisioningFailed": row.member.provisioning_error.is_some(),
            })
        })
        .collect::<Vec<_>>();
    let queued = team
        .tasks
        .values()
        .filter(|task| {
            task.state == TaskState::Queued
                && task.spec.dependencies.iter().any(|key| {
                    prerequisite(&team, key).is_some_and(|parent| {
                        wake.revisions.get(&parent.id) == Some(&parent.changed_at)
                    })
                })
        })
        .map(|task| json!({"taskId": task.id, "memberId": task.spec.member_id}))
        .collect::<Vec<_>>();
    Ok(json!({
        "batchId": wake.id,
        "reviewRevisions": wake.revisions,
        "rosterAtRevision": team.revision,
        "memberStatus": roster,
        "queuedFollowups": queued,
    }))
}

fn ready_notices(team: &store::TeamRecord) -> BTreeMap<String, u64> {
    use TaskState::*;
    let mut outcomes = BTreeMap::new();
    if !team.notice_enabled || team.view.dissolved {
        return outcomes;
    }
    let mut active = false;
    let mut urgent = false;
    for task in team.view.tasks.values() {
        match task.state {
            Preparing | Starting | Running | Releasing | Cancelling => active = true,
            TechnicalReview | Blocked
                if team.lead_notices.get(&task.id) != Some(&task.changed_at) =>
            {
                urgent |= task.state == Blocked;
                outcomes.insert(task.id.clone(), task.changed_at);
            }
            _ => (),
        }
    }
    // Do not let an unrelated long-running task starve a pre-authorized
    // continuation. The service, not a wake turn, rechecks its prerequisites
    // and starts the existing task exactly once after review.
    if active && !urgent {
        let prerequisites: std::collections::BTreeSet<_> = team
            .view
            .tasks
            .values()
            .filter(|task| task.state == Queued)
            .flat_map(|task| task.spec.dependencies.iter())
            .filter_map(|key| prerequisite(&team.view, key).map(|task| &task.id))
            .collect();
        outcomes.retain(|id, _| prerequisites.contains(id));
    }
    outcomes
}

async fn notify_lead(
    service: &TeamService,
    turns: &NativeTurns,
    project: &ProjectKey,
) -> TeamResult<bool> {
    use turns::WakeDelivery;
    let pending = service.store.read(|state| {
        Ok(state
            .active(project)
            .is_some_and(|team| team.lead_wake.is_some() || !ready_notices(team).is_empty()))
    })?;
    if !pending {
        return Ok(false);
    }
    let Some((team_id, wake, recovering)) = service.store.update(|state| {
        let Some(team) = state
            .teams
            .values_mut()
            .find(|t| !t.view.dissolved && &t.view.project == project)
        else {
            return Ok(None);
        };
        if let Some(wake) = &team.lead_wake {
            if wake.lead == team.view.lead {
                return Ok(Some((team.view.id.clone(), wake.clone(), true)));
            }
            team.lead_wake = None;
        }
        let revisions = ready_notices(team);
        if revisions.is_empty() {
            return Ok(None);
        }
        let wake = LeadWake {
            id: uuid::Uuid::new_v4().to_string(),
            lead: team.view.lead.clone(),
            revisions,
        };
        team.lead_wake = Some(wake.clone());
        Ok(Some((team.view.id.clone(), wake, false)))
    })?
    else {
        return Ok(false);
    };
    let status = if recovering {
        // Cancellation or a crash between admission and receipt is ambiguous.
        // Reconcile by the persisted identity, never submit a second turn.
        turns.wake_status(project, &wake.lead, &wake.id).await?
    } else {
        let notification = wake_summary(
            service.view(project, Some(&wake.lead.session_id))?,
            &wake,
        )?
        .to_string();
        turns
            .deliver_wake(project, &wake.lead, &wake.id, &notification)
            .await?
    };
    if status == WakeDelivery::Pending {
        // Keep this reservation while the native turn is queued or reviewing.
        return Ok(true);
    }
    let busy = matches!(status, WakeDelivery::Busy);
    let more = service.store.update(|state| {
        if let Some(team) = state.teams.get_mut(&team_id) {
            if team.lead_wake.as_ref().is_some_and(|w| w.id == wake.id) {
                team.lead_wake = None;
                if !busy && team.view.lead == wake.lead {
                    team.lead_notices.extend(wake.revisions);
                    return Ok(!ready_notices(team).is_empty());
                }
            }
        }
        Ok(false)
    })?;
    if busy {
        return Err(TeamError::Unavailable("lead queue busy"));
    }
    if matches!(status, WakeDelivery::Missing | WakeDelivery::Retired) {
        log::warn!("Team notification not replayed; review the retained deliveries manually");
    }
    Ok(more)
}

#[cfg(test)]
mod notification_tests {
    use super::*;
    use TaskState::*;

    fn record() -> store::TeamRecord {
        // Simulate a snapshot predating automatic lead notifications.
        serde_json::from_value(json!({
            "former": {}, "view": {
                "id": "team", "lead": {"sessionId":"lead", "epoch":1}, "originalMode":"Standard",
                "project":{"ownerRuntimeId":"here","canonicalWorkspaceId":"project","repoIdentity":"repo"},
                "revision":10,"dissolved":false,"members":{},"tasks":{}
            }
        })).unwrap()
    }
    fn task(id: &str, state: TaskState, changed_at: u64) -> TeamTask {
        TeamTask {
            id: id.into(),
            state,
            changed_at,
            spec: TaskSpec {
                member_id: id.into(),
                request_ref: "request".into(),
                objective: "investigate".into(),
                dependencies: vec![],
                scope: vec![],
                checks: vec![],
                kind: TaskKind::Analysis,
            },
            attempt: 1,
            turn_id: None,
            worktree: None,
            deliveries: vec![],
            note: None,
            commit: None,
            effect_error: None,
            release_to: None,
        }
    }
    #[test]
    fn wake_snapshot_excludes_old_unrelated_and_superseded_reports() {
        let mut team = record();
        for (id, revision) in [("old", 1), ("current", 2), ("changed", 4)] {
            team.view
                .tasks
                .insert(id.into(), task(id, TechnicalReview, revision));
            team.view.members.insert(
                id.into(),
                Member {
                    id: id.into(),
                    name: id.into(),
                    responsibility: String::new(),
                    binding: RoleBinding {
                        session_id: id.into(),
                        epoch: 1,
                    },
                    ready: true,
                    retired: false,
                    provisioning_error: None,
                },
            );
        }
        let lead = team.view.lead.clone();
        team.lead_wake = Some(LeadWake {
            id: "batch".into(),
            lead: lead.clone(),
            revisions: BTreeMap::from([("current".into(), 2), ("changed".into(), 3)]),
        });
        for id in ["idle", "removed"] {
            let mut member = team.view.members["current"].clone();
            member.id = id.into();
            member.binding.session_id = id.into();
            member.retired = id == "removed";
            team.view.members.insert(id.into(), member);
        }
        let scoped = team.wake_view("batch", &lead).unwrap();
        assert_eq!(scoped.tasks.len(), 1);
        assert!(scoped.tasks.contains_key("current"));
        assert_eq!(scoped.members.len(), 4);
        assert!(scoped.members.contains_key("idle"));
        assert!(scoped.members.contains_key("old"));
        assert!(!scoped.members.contains_key("removed"));
        assert_eq!(scoped.revision, team.view.revision);
        assert_eq!(team.view.tasks.len(), 3);
        assert!(team.wake_view("other", &lead).is_err());
        team.view.lead.epoch += 1;
        assert!(team.wake_view("batch", &lead).is_err());
    }
    #[test]
    fn no_historical_wake_and_one_notice_per_delivery_across_restart() {
        let mut team = record();
        team.view
            .tasks
            .insert("a".into(), task("a", TechnicalReview, 1));
        assert!(ready_notices(&team).is_empty());
        team.notice_enabled = true;
        team.view.tasks.insert("b".into(), task("b", Running, 2));
        assert!(ready_notices(&team).is_empty());
        team.view
            .tasks
            .insert("b".into(), task("b", TechnicalReview, 3));
        team.view.tasks.insert("c".into(), task("c", Queued, 4));
        let batch = ready_notices(&team);
        assert_eq!(batch.len(), 2);
        team.lead_notices = batch;
        let mut team: store::TeamRecord =
            serde_json::from_slice(&serde_json::to_vec(&team).unwrap()).unwrap();
        assert!(ready_notices(&team).is_empty());
        team.view
            .tasks
            .insert("b".into(), task("b", TechnicalReview, 6));
        assert_eq!(ready_notices(&team), BTreeMap::from([("b".into(), 6)]));
    }
    #[test]
    fn wake_only_announces_existing_dependants_of_current_reports() {
        let mut team = record();
        let wake = LeadWake {
            id: "batch".into(),
            lead: team.view.lead.clone(),
            revisions: BTreeMap::from([("a".into(), 1), ("stale".into(), 1)]),
        };
        for (id, revision) in [("a", 1), ("stale", 2)] {
            team.view.tasks.insert(id.into(), task(id, TechnicalReview, revision));
        }
        for (id, parent, state) in [
            ("next", "a", Queued),
            ("cancelled", "a", Cancelled),
            ("unrelated", "stale", Queued),
        ] {
            let mut dependent = task(id, state, 3);
            dependent.spec.dependencies.push(parent.into());
            team.view.tasks.insert(id.into(), dependent);
        }
        let summary = wake_summary(TeamProjection {
            can_create_team: false,
            role: Some(SessionRole::Lead(wake.lead.clone())),
            pending_user_count: 0,
            task_count: 5,
            completed_task_count: 0,
            member_rows: vec![],
            working: false,
            can_add_member: true,
            team: Some(team.view),
        }, &wake).unwrap();
        assert_eq!(summary["queuedFollowups"], json!([{"taskId":"next", "memberId":"next"}]));
        assert!(!summary.to_string().contains("investigate"));
    }

    #[test]
    fn authorized_followups_do_not_wait_for_unrelated_work_or_repeat_notices() {
        let mut team = record();
        team.notice_enabled = true;
        for (id, state, revision) in [
            ("upstream", TechnicalReview, 1),
            ("unrelated", TechnicalReview, 2),
            ("busy", Running, 3),
            ("next", Queued, 4),
        ] {
            team.view.tasks.insert(id.into(), task(id, state, revision));
        }
        let next = team.view.tasks.get_mut("next").unwrap();
        next.spec.dependencies.push("upstream".into());
        let notices = ready_notices(&team);
        assert_eq!(notices, BTreeMap::from([("upstream".into(), 1)]));
        team.lead_notices = notices;
        assert!(ready_notices(&team).is_empty());
        team.lead_notices.clear();
        team.view.tasks.get_mut("next").unwrap().state = Cancelled;
        assert!(ready_notices(&team).is_empty());
    }

    #[test]
    fn candidate_check_prioritizes_only_the_pinned_delivery() {
        let mut team = record();
        team.notice_enabled = true;
        let mut code = task("source", TechnicalReview, 1);
        code.spec.kind = TaskKind::Code;
        code.deliveries.push(Delivery {
            version: 2,
            attempt: code.attempt,
            evidence: DeliveryEvidence {
                summary: "ready".into(),
                change_ref: Some("commit".into()),
                source_digest: Some("digest".into()),
                artifacts: vec![],
                artifact_digest: None,
                checks: vec![],
            },
            review: None,
            feedback: None,
            approval: None,
        });
        team.view.tasks.insert(code.id.clone(), code);
        team.view.tasks.insert("busy".into(), task("busy", Running, 2));
        let mut check = task("check", Queued, 3);
        check.spec.dependencies.push("source@1".into());
        team.view.tasks.insert(check.id.clone(), check);
        assert!(ready_notices(&team).is_empty());
        team.view.tasks.get_mut("check").unwrap().spec.dependencies[0] = "source@2".into();
        assert_eq!(ready_notices(&team), BTreeMap::from([("source".into(), 1)]));
        team.view.tasks.get_mut("source").unwrap().attempt += 1;
        assert!(ready_notices(&team).is_empty());
    }

    #[test]
    fn blocker_interrupts_coalescing_but_progress_and_cancellation_do_not_wake() {
        let mut team = record();
        team.notice_enabled = true;
        team.view.tasks.insert("a".into(), task("a", Running, 3));
        team.view.tasks.insert("b".into(), task("b", Cancelled, 4));
        assert!(ready_notices(&team).is_empty());
        team.view.tasks.insert("c".into(), task("c", Blocked, 5));
        assert_eq!(ready_notices(&team), BTreeMap::from([("c".into(), 5)]));
        team.view.dissolved = true;
        assert!(ready_notices(&team).is_empty());
    }
}
