use super::*;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

#[derive(Default)]
struct Sessions {
    members: Mutex<BTreeSet<String>>,
    starts: Mutex<BTreeSet<String>>,
    releases: AtomicUsize,
    admission_busy: AtomicBool,
    writer_busy: AtomicBool,
    has_history: AtomicBool,
}

#[async_trait]
impl TeamSessionPort for Sessions {
    async fn verify_session(&self, _: &ProjectKey, session_id: &str) -> TeamResult<String> {
        if session_id.is_empty() {
            return Err(TeamError::NotFound("session"));
        }
        tokio::task::yield_now().await;
        Ok("agent".into())
    }
    async fn verify_activation(
        &self,
        project: &ProjectKey,
        session_id: &str,
    ) -> TeamResult<String> {
        if self.has_history.load(Ordering::SeqCst) {
            return Err(TeamError::Conflict("session already has history"));
        }
        self.verify_session(project, session_id).await
    }
    fn lock_idle_session(&self, _: &str) -> TeamResult<Box<dyn Send>> {
        if self.admission_busy.load(Ordering::SeqCst) {
            return Err(TeamError::Conflict("session is busy"));
        }
        Ok(Box::new(()))
    }
    async fn lock_activation_storage(&self, _: &ProjectKey, _: &str) -> TeamResult<Box<dyn Send>> {
        if self.writer_busy.load(Ordering::SeqCst) {
            return Err(TeamError::Conflict("session writer is busy"));
        }
        Ok(Box::new(()))
    }
    async fn ensure_member(
        &self,
        _: &ProjectKey,
        _: &RoleBinding,
        member: &Member,
    ) -> TeamResult<()> {
        self.members
            .lock()
            .unwrap()
            .insert(member.binding.session_id.clone());
        Ok(())
    }
    fn supports_task(&self, _: &ProjectKey, _: TaskKind) -> bool {
        true
    }
    async fn start(&self, op: &str, execution: &TaskExecution) -> TeamResult<()> {
        assert!(execution.task.turn_id.is_some());
        assert_eq!(
            execution.task.worktree.is_some(),
            execution.task.spec.kind == TaskKind::Code
        );
        self.starts.lock().unwrap().insert(op.to_owned());
        Ok(())
    }
    async fn release(&self, _: &str, _: &TaskExecution, _: bool) -> TeamResult<()> {
        self.releases.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Default)]
struct Git {
    prepared: Mutex<BTreeSet<String>>,
    commits: Mutex<BTreeMap<String, CommitReceipt>>,
    cleanup_calls: AtomicUsize,
    lose_receipt: AtomicBool,
    cleanup_failed: AtomicBool,
}

#[async_trait]
impl TeamGitPort for Git {
    fn supports(&self, _: &ProjectKey) -> bool {
        true
    }
    async fn prepare(&self, op: &str, _: &TaskExecution) -> TeamResult<WorktreeRef> {
        self.prepared.lock().unwrap().insert(op.to_owned());
        Ok(WorktreeRef {
            handle: "tree".into(),
            baseline_ref: "base".into(),
        })
    }
    async fn integrate(
        &self,
        op: &str,
        run: &TaskExecution,
        approval: &Approval,
    ) -> TeamResult<CommitReceipt> {
        let commit = self
            .commits
            .lock()
            .unwrap()
            .entry(op.into())
            .or_insert_with(|| CommitReceipt {
                commit_id: format!("commit-{}", run.task.id),
                parent_id: "parent".into(),
                source_digest: approval.source_digest.clone(),
            })
            .clone();
        if self.lose_receipt.swap(false, Ordering::SeqCst) {
            return Err(TeamError::Adapter("receipt lost".into()));
        }
        Ok(commit)
    }
    async fn cleanup(
        &self,
        _: &str,
        run: &TaskExecution,
        commit: &CommitReceipt,
    ) -> TeamResult<()> {
        assert_eq!(run.task.commit.as_ref(), Some(commit));
        self.cleanup_calls.fetch_add(1, Ordering::SeqCst);
        if self.cleanup_failed.swap(false, Ordering::SeqCst) {
            return Err(TeamError::Adapter("cleanup busy".into()));
        }
        Ok(())
    }
}

fn project() -> ProjectKey {
    ProjectKey {
        owner_runtime_id: "owner".into(),
        canonical_workspace_id: "workspace".into(),
        repo_identity: "repo".into(),
    }
}
fn user() -> TeamActor {
    TeamActor::User {
        actor_id: "tester".into(),
    }
}
fn snapshot(service: &TeamService) -> TeamView {
    service.view(&project(), None).unwrap().team.unwrap()
}
fn lead(service: &TeamService) -> TeamActor {
    TeamActor::Lead(snapshot(service).lead)
}
fn mutation(service: &TeamService, op: &str, action: TeamAction) -> Mutation {
    let team = service.view(&project(), None).unwrap().team;
    Mutation {
        operation_id: op.into(),
        expected_revision: team.as_ref().map_or(0, |t| t.revision),
        expected_team_id: team.map(|t| t.id),
        action,
    }
}
fn open(dir: &Path, sessions: &Arc<Sessions>, git: Option<Arc<dyn TeamGitPort>>) -> TeamService {
    TeamService::open_store(dir, sessions.clone(), git).unwrap()
}
async fn apply(
    service: &TeamService,
    actor: TeamActor,
    op: &str,
    action: TeamAction,
) -> TeamResult<MutationReceipt> {
    service
        .apply(&project(), &actor, mutation(service, op, action))
        .await
}
async fn activate(service: &TeamService) {
    apply(
        service,
        user(),
        "activate",
        TeamAction::Activate {
            session_id: "lead".into(),
        },
    )
    .await
    .unwrap();
}
async fn drive(service: &TeamService) {
    for _ in 0..20 {
        if !service.drive(&project()).await.unwrap() {
            return;
        }
    }
    panic!("driver failed to reach a stable state");
}
async fn add(service: &TeamService, name: &str) -> String {
    let member = apply(
        service,
        user(),
        name,
        TeamAction::AddMember {
            name: name.into(),
            responsibility: "delivery".into(),
        },
    )
    .await
    .unwrap()
    .object_id
    .unwrap();
    drive(service).await;
    member
}
async fn dispatch(
    service: &TeamService,
    member: &str,
    op: &str,
    kind: TaskKind,
    scope: &str,
    dependencies: Vec<String>,
) -> TeamResult<String> {
    apply(
        service,
        lead(service),
        op,
        TeamAction::Dispatch {
            spec: TaskSpec {
                member_id: member.into(),
                request_ref: "request".into(),
                objective: "deliver".into(),
                dependencies,
                scope: vec![scope.into()],
                checks: vec!["check".into()],
                kind,
            },
        },
    )
    .await
    .map(|r| r.object_id.unwrap())
}
fn actor_and_task(service: &TeamService, task_id: &str) -> (TeamActor, TeamTask) {
    let view = snapshot(service);
    let task = view.tasks[task_id].clone();
    let binding = view.members[&task.spec.member_id].binding.clone();
    (
        TeamActor::Member {
            binding,
            turn_id: task.turn_id.clone().unwrap(),
        },
        task,
    )
}
fn evidence(digest: &str) -> DeliveryEvidence {
    DeliveryEvidence {
        summary: "done".into(),
        change_ref: Some("change".into()),
        source_digest: Some(digest.into()),
        artifacts: vec!["artifact".into()],
        artifact_digest: Some("artifact-digest".into()),
        checks: vec!["passed".into()],
    }
}
async fn deliver(service: &TeamService, task_id: &str, op: &str, evidence: DeliveryEvidence) {
    let (actor, task) = actor_and_task(service, task_id);
    apply(
        service,
        actor,
        op,
        TeamAction::Report {
            task_id: task_id.into(),
            attempt: task.attempt,
            report: TaskReport::Delivery(evidence),
        },
    )
    .await
    .unwrap();
    assert_eq!(snapshot(service).tasks[task_id].state, TaskState::Releasing);
    drive(service).await;
    assert_eq!(
        snapshot(service).tasks[task_id].state,
        TaskState::TechnicalReview
    );
}
async fn review(service: &TeamService, task_id: &str, version: u64, op: &str, passed: bool) {
    apply(
        service,
        lead(service),
        op,
        TeamAction::Review {
            task_id: task_id.into(),
            version,
            decision: ReviewDecision {
                passed,
                note: "review evidence".into(),
            },
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn project_uniqueness_operation_replay_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    assert!(TeamService::open_store(dir.path(), sessions.clone(), None).is_err());
    let key = project();
    let actor = user();
    let first = mutation(
        &service,
        "first",
        TeamAction::Activate {
            session_id: "lead-a".into(),
        },
    );
    let second = mutation(
        &service,
        "second",
        TeamAction::Activate {
            session_id: "lead-b".into(),
        },
    );
    let (a, b) = tokio::join!(
        service.apply(&key, &actor, first.clone()),
        service.apply(&key, &actor, second.clone())
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let (request, receipt) = if let Ok(receipt) = a {
        (first, receipt)
    } else {
        (second, b.unwrap())
    };
    let member = apply(
        &service,
        user(),
        "member",
        TeamAction::AddMember {
            name: "native".into(),
            responsibility: "QA".into(),
        },
    )
    .await
    .unwrap()
    .object_id
    .unwrap();
    let reserved = snapshot(&service).members[&member].binding.clone();
    assert!(!snapshot(&service).members[&member].ready);
    drop(service);
    let service = open(dir.path(), &sessions, None);
    assert_eq!(
        service.apply(&key, &actor, request.clone()).await.unwrap(),
        receipt
    );
    let mut changed = request;
    changed.action = TeamAction::Activate {
        session_id: "other".into(),
    };
    assert!(matches!(
        service.apply(&key, &actor, changed).await,
        Err(TeamError::Conflict(_))
    ));
    drive(&service).await;
    assert_eq!(snapshot(&service).members[&member].binding, reserved);
    assert_eq!(service.active_projects().unwrap(), vec![key]);
    assert!(service
        .session_role(&reserved.session_id)
        .unwrap()
        .unwrap()
        .is_internal());
    assert_eq!(sessions.members.lock().unwrap().len(), 1);
    assert!(sessions.starts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn analysis_dependencies_no_parallel_member_and_unreported_turn_is_not_done() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let member = add(&service, "analyst").await;
    assert!(matches!(
        dispatch(
            &service,
            &member,
            "unsupported",
            TaskKind::Code,
            "src",
            vec![]
        )
        .await,
        Err(TeamError::Unavailable(_))
    ));
    let first = dispatch(
        &service,
        &member,
        "first-task",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    let second = dispatch(
        &service,
        &member,
        "second-task",
        TaskKind::Analysis,
        "src",
        vec![first.clone()],
    )
    .await
    .unwrap();
    let third = dispatch(
        &service,
        &member,
        "third-task",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    drive(&service).await;
    let view = snapshot(&service);
    assert_eq!(view.tasks[&first].state, TaskState::Running);
    assert_eq!(view.tasks[&second].state, TaskState::Queued);
    assert_eq!(view.tasks[&third].state, TaskState::Queued);
    assert_eq!(member_status(&service, &member), TeamMemberState::Working);
    drop(service);
    let service = open(dir.path(), &sessions, None);
    let attempts = service.running_attempts(&project()).unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].task.id, first);
    assert!(!service.drive(&project()).await.unwrap());
    assert_eq!(sessions.starts.lock().unwrap().len(), 1);
    let task = &view.tasks[&first];
    let binding = &view.members[&member].binding;
    let turn = task.turn_id.as_deref().unwrap();
    assert!(service.execution(&project(), binding, turn).is_ok());
    assert!(service
        .settle_unreported(
            &project(),
            binding,
            turn,
            "finished without structured result"
        )
        .unwrap());
    assert!(!service
        .settle_unreported(&project(), binding, turn, "duplicate settlement")
        .unwrap());
    assert!(service.execution(&project(), binding, turn).is_err());
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&first].state, TaskState::Blocked);
    assert_eq!(snapshot(&service).tasks[&second].state, TaskState::Queued);
    assert_eq!(snapshot(&service).tasks[&third].state, TaskState::Running);
    assert_eq!(member_status(&service, &member), TeamMemberState::Working);
    deliver(&service, &third, "analysis-report", evidence("report")).await;
    review(&service, &third, 1, "analysis-review", true).await;
    assert_eq!(snapshot(&service).tasks[&third].state, TaskState::Completed);
    assert_eq!(member_status(&service, &member), TeamMemberState::Idle);
    assert_eq!(sessions.starts.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn code_rework_keeps_tree_role_transfer_keeps_results_and_recovery_never_resubmits_commit() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let git = Arc::new(Git::default());
    let service = open(dir.path(), &sessions, Some(git.clone()));
    activate(&service).await;
    let member = add(&service, "developer").await;
    let task = dispatch(&service, &member, "dispatch", TaskKind::Code, "src", vec![])
        .await
        .unwrap();
    drive(&service).await;
    let (old_member, initial) = actor_and_task(&service, &task);
    deliver(&service, &task, "delivery-1", evidence("v1")).await;
    review(&service, &task, 1, "technical-reject", false).await;
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&task].worktree, initial.worktree);
    assert_eq!(snapshot(&service).tasks[&task].attempt, 2);
    assert!(apply(
        &service,
        old_member,
        "late",
        TeamAction::Report {
            task_id: task.clone(),
            attempt: 1,
            report: TaskReport::Progress("late".into())
        }
    )
    .await
    .is_err());
    deliver(&service, &task, "delivery-2", evidence("v2")).await;
    review(&service, &task, 2, "technical-pass-2", true).await;
    assert_eq!(
        service
            .view(&project(), Some("lead"))
            .unwrap()
            .pending_user_count,
        1
    );
    apply(
        &service,
        user(),
        "user-reject",
        TeamAction::Reject {
            task_id: task.clone(),
            version: 2,
            feedback: "device regression".into(),
        },
    )
    .await
    .unwrap();
    drive(&service).await;

    let before = snapshot(&service);
    let retry = &before.tasks[&task];
    assert_eq!(retry.worktree, initial.worktree);
    assert_eq!(turns::assignment_card(retry)["revision"]["source"], "user");
    let prompt = turns::assignment_message(retry).unwrap();
    assert!(prompt.contains("用户退回 v2") && prompt.contains("device regression"));
    assert!(!prompt.contains("review evidence"));
    let old_lead = before.lead.clone();
    let transfer = service
        .transfer_role(&project(), &old_lead, "next", before.revision, "handoff")
        .await
        .unwrap();
    assert_eq!(
        transfer,
        service
            .transfer_role(&project(), &old_lead, "next", before.revision, "handoff")
            .await
            .unwrap()
    );
    assert!(
        matches!(service.session_role("lead").unwrap(), Some(SessionRole::Former { successor_session_id: Some(next), .. }) if next == "next")
    );
    deliver(&service, &task, "delivery-3", evidence("v3")).await;
    assert!(matches!(
        service.lead_updates(&project(), &old_lead, 0),
        Err(TeamError::Denied(_))
    ));
    let current = snapshot(&service).lead;
    let (_, changes) = service
        .lead_updates(&project(), &current, transfer.revision)
        .unwrap();
    assert_eq!(changes[0].id, task);
    let outdated_review = TeamAction::Review {
        task_id: task.clone(),
        version: 3,
        decision: ReviewDecision {
            passed: true,
            note: "reviewed".into(),
        },
    };
    assert!(matches!(
        apply(
            &service,
            TeamActor::Lead(old_lead),
            "old-review",
            outdated_review
        )
        .await,
        Err(TeamError::Denied(_))
    ));
    review(&service, &task, 3, "technical-pass-3", true).await;
    assert_eq!(git.prepared.lock().unwrap().len(), 1);
    assert_eq!(git.commits.lock().unwrap().len(), 0);
    let accept = |version, digest: &str| TeamAction::Accept {
        task_id: task.clone(),
        version,
        source_digest: digest.into(),
        artifact_digest: Some("artifact-digest".into()),
    };
    assert!(matches!(
        apply(&service, user(), "old-approval", accept(2, "v2")).await,
        Err(TeamError::Conflict(_))
    ));
    assert!(matches!(
        apply(&service, user(), "digest-mismatch", accept(3, "wrong")).await,
        Err(TeamError::Conflict(_))
    ));
    assert!(matches!(
        apply(&service, lead(&service), "model-approval", accept(3, "v3")).await,
        Err(TeamError::Denied(_))
    ));
    let approval = mutation(&service, "user-approval", accept(3, "v3"));
    let receipt = service
        .apply(&project(), &user(), approval.clone())
        .await
        .unwrap();
    git.lose_receipt.store(true, Ordering::SeqCst);
    assert!(service.drive(&project()).await.is_err());
    assert_eq!(
        snapshot(&service).tasks[&task].state,
        TaskState::Integrating
    );
    assert_eq!(git.cleanup_calls.load(Ordering::SeqCst), 0);
    drop(service);
    let service = open(dir.path(), &sessions, Some(git.clone()));
    assert_eq!(
        service.apply(&project(), &user(), approval).await.unwrap(),
        receipt
    );
    assert!(service.drive(&project()).await.unwrap());
    assert_eq!(snapshot(&service).tasks[&task].state, TaskState::Cleaning);
    git.cleanup_failed.store(true, Ordering::SeqCst);
    assert!(service.drive(&project()).await.is_err());
    drop(service);
    let service = open(dir.path(), &sessions, Some(git.clone()));
    drive(&service).await;
    let final_task = &snapshot(&service).tasks[&task];
    assert_eq!(final_task.state, TaskState::Completed);
    assert_eq!(final_task.deliveries.len(), 3);
    assert_eq!(git.commits.lock().unwrap().len(), 1);
    assert_eq!(git.cleanup_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn overlapping_scopes_wait_cancel_fences_late_reports_and_preserves_tree() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, Some(Arc::new(Git::default())));
    activate(&service).await;
    let a = add(&service, "first").await;
    let b = add(&service, "second").await;
    assert!(matches!(
        dispatch(
            &service,
            &a,
            "bad-scope",
            TaskKind::Code,
            "src/../.git",
            vec![]
        )
        .await,
        Err(TeamError::Invalid(_))
    ));
    let first = dispatch(&service, &a, "one", TaskKind::Code, "src", vec![])
        .await
        .unwrap();
    let second = dispatch(&service, &b, "two", TaskKind::Code, "SRC/module", vec![])
        .await
        .unwrap();
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&second].state, TaskState::Queued);
    let (member, running) = actor_and_task(&service, &first);
    apply(
        &service,
        user(),
        "cancel",
        TeamAction::Cancel {
            task_id: first.clone(),
            reason: "stop".into(),
        },
    )
    .await
    .unwrap();
    assert!(apply(
        &service,
        member,
        "late-result",
        TeamAction::Report {
            task_id: first.clone(),
            attempt: running.attempt,
            report: TaskReport::Delivery(evidence("late"))
        }
    )
    .await
    .is_err());
    drive(&service).await;
    let current = snapshot(&service);
    assert_eq!(current.tasks[&first].state, TaskState::Cancelled);
    assert_eq!(current.tasks[&first].worktree, running.worktree);
    assert_eq!(current.tasks[&second].state, TaskState::Running);
}

#[tokio::test]
async fn stale_request_cannot_dissolve_replacement_team() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path(), &Arc::new(Sessions::default()), None);
    activate(&service).await;
    let actor = user();
    let stale = mutation(&service, "stale-dissolve", TeamAction::Dissolve);
    apply(&service, actor.clone(), "dissolve", TeamAction::Dissolve)
        .await
        .unwrap();
    assert!(
        service
            .team_by_id(&project(), stale.expected_team_id.as_ref().unwrap())
            .unwrap()
            .dissolved
    );
    apply(
        &service,
        actor.clone(),
        "activate-next",
        TeamAction::Activate {
            session_id: "lead-next".into(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        service.apply(&project(), &actor, stale).await,
        Err(TeamError::Conflict(_))
    ));
}

#[test]
fn unknown_store_version_is_not_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    drop(open(dir.path(), &sessions, None));
    let db = rusqlite::Connection::open(dir.path().join("teams.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO team_snapshot VALUES (1, 99, 'newer format')",
        [],
    )
    .unwrap();
    assert!(matches!(
        TeamService::open_store(dir.path(), sessions, None),
        Err(TeamError::Unavailable(_))
    ));
    let value: String = db
        .query_row("SELECT contents FROM team_snapshot", [], |r| r.get(0))
        .unwrap();
    assert_eq!(value, "newer format");
}

#[tokio::test]
async fn team_command_requires_authorized_source_and_keeps_receipts() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = Arc::new(open(dir.path(), &sessions, None));
    assert!(team_command("lead", json!({}))
        .await
        .unwrap_err()
        .starts_with("unsupported_in_native_host:"));
    let run = |session: &'static str, body| {
        with_user_team_command_context(
            service.clone(),
            project(),
            session.into(),
            "verified-user".into(),
            team_command(session, body),
        )
    };
    assert_eq!(run("lead", json!({})).await.unwrap()["canCreateTeam"], true);
    assert!(run("lead", json!({"sessionId": "other"})).await.is_err());
    assert!(run("lead", json!({"actorId": "untrusted"})).await.is_err());
    let mut create = json!({"mutation": {
        "operationId": "wire-activate", "expectedTeamId": null, "expectedRevision": 0,
        "action": {"type": "activate", "sessionId": "other"}
    }});
    assert!(run("lead", create.clone()).await.is_err());
    create["mutation"]["action"]["sessionId"] = json!("lead");
    sessions.admission_busy.store(true, Ordering::SeqCst);
    assert!(run("lead", create.clone())
        .await
        .unwrap_err()
        .contains("busy"));
    assert!(service.active_projects().unwrap().is_empty());
    sessions.admission_busy.store(false, Ordering::SeqCst);
    sessions.writer_busy.store(true, Ordering::SeqCst);
    assert!(run("lead", create.clone())
        .await
        .unwrap_err()
        .contains("writer is busy"));
    assert!(service
        .project_team("owner", "workspace")
        .unwrap()
        .is_none());
    sessions.writer_busy.store(false, Ordering::SeqCst);
    let created = run("lead", create.clone()).await.unwrap();
    sessions.writer_busy.store(true, Ordering::SeqCst);
    assert_eq!(run("lead", create).await.unwrap(), created);
    sessions.writer_busy.store(false, Ordering::SeqCst);
    assert_eq!(
        run("other", json!({})).await.unwrap()["canCreateTeam"],
        false
    );
    let before = snapshot(&service);
    service
        .transfer_role(
            &project(),
            &before.lead,
            "next",
            before.revision,
            "handoff-wire",
        )
        .await
        .unwrap();
    let add = json!({"mutation": mutation(&service, "wire-add", TeamAction::AddMember {
        name: "analyst".into(), responsibility: "analysis".into()
    })});
    assert!(run("lead", add.clone())
        .await
        .unwrap_err()
        .contains("current lead"));
    run("next", add).await.unwrap();
    drive(&service).await;
    let next = run("next", json!({})).await.unwrap();
    assert_eq!(next["role"]["lead"]["epoch"], 2);
    assert_eq!(next["memberRows"][0]["state"], "idle");
    assert!(sessions.starts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn native_command_wire_gates_first_send_and_provisions_without_git() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    let project = ProjectKey {
        repo_identity: NON_GIT_PROJECT.into(),
        ..project()
    };
    let request = json!({
        "sessionId": "lead", "workspaceId": "workspace", "mutation": {
            "operationId": "first", "expectedTeamId": null, "expectedRevision": 0,
            "action": {"type": "activate", "sessionId": "lead"}
        }
    });
    sessions.has_history.store(true, Ordering::SeqCst);
    let view = service
        .team_command(&project, "lead", &user(), json!({}))
        .await
        .unwrap();
    assert_eq!(view["canCreateTeam"], false);
    assert!(service
        .team_command(&project, "lead", &user(), request.clone())
        .await
        .is_err());
    assert!(service
        .project_team("owner", "workspace")
        .unwrap()
        .is_none());

    sessions.has_history.store(false, Ordering::SeqCst);
    let activated = service
        .team_command(&project, "lead", &user(), request.clone())
        .await
        .unwrap();
    sessions.has_history.store(true, Ordering::SeqCst);
    assert_eq!(
        service
            .team_command(&project, "lead", &user(), request)
            .await
            .unwrap(),
        activated
    );
    let (key, lookup) = service.project_team("owner", "workspace").unwrap().unwrap();
    assert_eq!(key, project);
    assert_eq!(
        json!(lookup),
        json!({"teamId": activated["teamId"], "leadSessionId": "lead"})
    );
    assert!(service.project_team("peer", "workspace").unwrap().is_none());
    assert!(service.project_team("owner", "other").unwrap().is_none());

    let added = service
        .team_command(
            &project,
            "lead",
            &user(),
            json!({"mutation": {
                "operationId": "add", "expectedTeamId": activated["teamId"], "expectedRevision": 1,
                "action": {"type": "add_member", "name": "Analyst", "responsibility": "Read only"}
            }}),
        )
        .await
        .unwrap();
    assert_eq!(added["revision"], 2);
    assert!(service.drive(&project).await.unwrap());
    let view = service
        .team_command(&project, "lead", &user(), json!({}))
        .await
        .unwrap();
    assert_eq!(view["memberRows"][0]["member"]["ready"], true);
    let team = service.view(&project, None).unwrap().team.unwrap();
    for kind in [TaskKind::Code, TaskKind::Analysis] {
        let result = service
            .apply(
                &project,
                &TeamActor::Lead(team.lead.clone()),
                Mutation {
                    operation_id: format!("dispatch-{kind:?}"),
                    expected_team_id: Some(team.id.clone()),
                    expected_revision: team.revision,
                    action: TeamAction::Dispatch {
                        spec: TaskSpec {
                            member_id: added["objectId"].as_str().unwrap().into(),
                            request_ref: "request".into(),
                            objective: "Read files".into(),
                            dependencies: vec![],
                            scope: if kind == TaskKind::Code {
                                vec!["src".into()]
                            } else {
                                vec![]
                            },
                            checks: vec![],
                            kind,
                        },
                    },
                },
            )
            .await;
        assert_eq!(result.is_ok(), kind == TaskKind::Analysis, "{result:?}");
    }
}

#[tokio::test]
async fn approved_roster_is_atomic_and_edits_preserve_member_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let actor = lead(&service);
    let request = serde_json::json!(["add_team_member", "batch"]);
    let batch = |a: &str, b: &str| TeamAction::AddMembers {
        members: [a, b]
            .into_iter()
            .map(|name| MemberDraft {
                name: name.into(),
                responsibility: "Check".into(),
            })
            .collect(),
    };
    let create = mutation(&service, "batch", batch("A", "B"));
    let receipt = service
        .apply_model(&project(), &actor, create.clone(), &request)
        .await
        .unwrap();
    assert_eq!(receipt.revision, create.expected_revision + 1);
    assert_eq!(
        service
            .apply_model(&project(), &actor, create, &request)
            .await
            .unwrap(),
        receipt
    );
    let before = snapshot(&service);
    assert_eq!(before.members.len(), 2);
    let conflict = mutation(&service, "conflict", batch("C", " a "));
    assert!(service
        .apply_model(&project(), &actor, conflict, &request)
        .await
        .is_err());
    assert_eq!(snapshot(&service), before);
    drive(&service).await;
    let member = before.members.values().find(|m| m.name == "A").unwrap();
    let edit = |name: &str| TeamAction::EditMember {
        member_id: member.id.clone(),
        name: name.into(),
        responsibility: "Review".into(),
    };
    assert!(apply(&service, actor, "model-edit", edit("X"))
        .await
        .is_err());
    assert!(apply(&service, user(), "duplicate-edit", edit("b"))
        .await
        .is_err());
    apply(&service, user(), "rename", edit("X")).await.unwrap();
    let (_, lookup) = service.project_team("owner", "workspace").unwrap().unwrap();
    let label = &lookup.member_sessions[&member.binding.session_id];
    assert_eq!(label.name, "X");
    assert_eq!(label.id, member.id);
}

#[tokio::test]
async fn model_add_member_checks_role_revision_and_duplicate_names_atomically() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let actor = lead(&service);
    let request = json!(["add_team_member", "approved request"]);
    let create = mutation(
        &service,
        "first-model-add",
        TeamAction::AddMember {
            name: "Analyst".into(),
            responsibility: "Analyze".into(),
        },
    );
    let mut wrong_team = create.clone();
    wrong_team.expected_team_id = Some("another-team".into());
    assert!(service
        .apply_model(&project(), &actor, wrong_team, &request)
        .await
        .is_err());
    let receipt = service
        .apply_model(&project(), &actor, create.clone(), &request)
        .await
        .unwrap();
    assert_eq!(
        service
            .apply_model(&project(), &actor, create.clone(), &request)
            .await
            .unwrap(),
        receipt
    );
    assert!(service
        .apply_model(
            &project(),
            &actor,
            create.clone(),
            &json!(["changed request"])
        )
        .await
        .is_err());

    let member = snapshot(&service).members[receipt.object_id.as_deref().unwrap()]
        .binding
        .clone();
    let duplicate = mutation(
        &service,
        "next-model-add",
        TeamAction::AddMember {
            name: "  analyst ".into(),
            responsibility: "Different task".into(),
        },
    );
    assert!(service
        .apply_model(&project(), &actor, duplicate, &request)
        .await
        .unwrap_err()
        .to_string()
        .contains("already exists"));
    let distinct = mutation(
        &service,
        "different-model-add",
        TeamAction::AddMember {
            name: "Designer".into(),
            responsibility: "Design".into(),
        },
    );
    let member_actor = TeamActor::Member {
        binding: member,
        turn_id: "turn".into(),
    };
    assert!(service
        .apply_model(&project(), &member_actor, distinct.clone(), &request)
        .await
        .is_err());
    let forged = TeamActor::Lead(RoleBinding {
        session_id: "lead".into(),
        epoch: 2,
    });
    assert!(service
        .apply_model(&project(), &forged, distinct.clone(), &request)
        .await
        .is_err());
    let stale = Mutation {
        expected_revision: create.expected_revision,
        ..distinct
    };
    assert!(service
        .apply_model(&project(), &actor, stale, &request)
        .await
        .is_err());
    let team = snapshot(&service);
    assert_eq!(team.members.len(), 1);
    assert_eq!(team.revision, receipt.revision);
}

#[tokio::test]
async fn legacy_activation_receipt_replays_without_readmitting_the_session() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    let request = json!({"mutation": {
        "operationId": "legacy-activate", "expectedTeamId": null, "expectedRevision": 0,
        "action": {"type": "activate", "sessionId": "lead"}
    }});
    let activated = service
        .team_command(&project(), "lead", &user(), request.clone())
        .await
        .unwrap();
    drop(service);

    let store = super::store::Store::open(dir.path()).unwrap();
    store
        .update(|state| {
            state.receipts.get_mut("legacy-activate").unwrap().request[2]["action"] =
                json!({"type": "activate", "session_id": "lead"});
            Ok(())
        })
        .unwrap();
    drop(store);

    sessions.has_history.store(true, Ordering::SeqCst);
    sessions.writer_busy.store(true, Ordering::SeqCst);
    let service = open(dir.path(), &sessions, None);
    assert_eq!(
        service
            .team_command(&project(), "lead", &user(), request)
            .await
            .unwrap(),
        activated,
    );
    assert_eq!(
        service
            .project_team("owner", "workspace")
            .unwrap()
            .unwrap()
            .1
            .lead_session_id,
        "lead",
    );
}

#[tokio::test]
async fn repository_identity_change_cannot_allocate_a_second_supervisor() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let alternate = ProjectKey {
        repo_identity: NON_GIT_PROJECT.into(),
        ..project()
    };
    let result = service
        .apply(
            &alternate,
            &user(),
            Mutation {
                operation_id: "other".into(),
                expected_team_id: None,
                expected_revision: 0,
                action: TeamAction::Activate {
                    session_id: "second".into(),
                },
            },
        )
        .await;
    assert!(matches!(result, Err(TeamError::Conflict(_))));
    let (key, lookup) = service.project_team("owner", "workspace").unwrap().unwrap();
    assert_eq!(key, project());
    assert_eq!(lookup.lead_session_id, "lead");
}

#[tokio::test]
async fn agent_cannot_claim_the_user_approval_path() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let actor = lead(&service);
    let accept = mutation(
        &service,
        "forged-approval",
        TeamAction::Accept {
            task_id: "task".into(),
            version: 1,
            source_digest: "source".into(),
            artifact_digest: None,
        },
    );
    let error = service
        .team_command(&project(), "lead", &actor, json!({"mutation": accept}))
        .await
        .unwrap_err();
    assert!(error.contains("authenticated user required"));
}

fn batch(team: &TeamView, op: &str, action: TeamBatch) -> BatchMutation {
    BatchMutation {
        operation_id: op.into(),
        expected_team_id: team.id.clone(),
        expected_revision: team.revision,
        action,
    }
}

fn analysis_spec(member: &str, objective: &str) -> TaskSpec {
    TaskSpec {
        member_id: member.into(),
        request_ref: "request".into(),
        objective: objective.into(),
        dependencies: Vec::new(),
        scope: Vec::new(),
        checks: Vec::new(),
        kind: TaskKind::Analysis,
    }
}

#[tokio::test]
async fn batch_dependencies_resolve_only_unique_earlier_request_refs() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let first = add(&service, "first").await;
    let second = add(&service, "second").await;
    let actor = lead(&service);
    let before = snapshot(&service);
    let spec = |member: &str, name: &str, deps: &[&str]| TaskSpec {
        request_ref: name.into(),
        dependencies: deps.iter().map(|d| (*d).to_owned()).collect(),
        ..analysis_spec(member, name)
    };
    let a = spec(&first, "a", &[]);
    let b = spec(&second, "b", &["@a"]);
    for specs in [
        vec![a.clone(), spec(&second, "b", &["@unknown"])],
        vec![a.clone(), spec(&second, "b", &["@b"])],
        vec![b.clone(), a.clone()],
        vec![a.clone(), a.clone(), b.clone()],
        vec![a.clone(), b.clone(), a.clone()],
        vec![a.clone(), spec(&second, "b", &["@a", "@a"])],
    ] {
        let request = serde_json::json!([before.id, "dispatch_team_task", {"tasks": specs}]);
        let mutation = batch(&before, "refs", TeamBatch::Dispatch(specs));
        assert!(matches!(
            service
                .apply_model_batch(&project(), &actor, mutation, &request)
                .await,
            Err(TeamError::Invalid(_))
        ));
        assert_eq!(snapshot(&service), before);
    }
    let specs = vec![a, b];
    let request = serde_json::json!([before.id, "dispatch_team_task", {"tasks": specs}]);
    let mutation = batch(&before, "refs", TeamBatch::Dispatch(specs));
    let receipt = service
        .apply_model_batch(&project(), &actor, mutation.clone(), &request)
        .await
        .unwrap();
    let replay = service
        .apply_model_batch(&project(), &actor, mutation, &request)
        .await
        .unwrap();
    assert_eq!(receipt.object_ids, replay.object_ids);
    let ids = &receipt.object_ids;
    drive(&service).await;
    let view = snapshot(&service);
    assert_eq!(view.tasks.len(), 2);
    assert_eq!(view.tasks[&ids[1]].spec.dependencies, ids[..1]);
    assert_eq!(view.tasks[&ids[1]].state, TaskState::Queued);
    deliver(&service, &ids[0], "proof", evidence("v1")).await;
    review(&service, &ids[0], 1, "pass", true).await;
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&ids[1]].state, TaskState::Running);
}

#[tokio::test]
async fn batch_dispatch_is_atomic_and_replays_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let first = add(&service, "first").await;
    let second = add(&service, "second").await;
    let actor = lead(&service);
    let seen = snapshot(&service);
    let old_task = dispatch(
        &service,
        &second,
        "unrelated",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    drive(&service).await;
    let before = snapshot(&service);
    let specs = vec![analysis_spec(&first, "one"), analysis_spec(&second, "two")];
    let correct = batch(&seen, "batch-dispatch", TeamBatch::Dispatch(specs.clone()));
    let request = serde_json::json!([seen.id, "dispatch_team_task", {"tasks": specs}]);
    let mut invalid = correct.clone();
    invalid.action =
        TeamBatch::Dispatch(vec![specs[0].clone(), analysis_spec("other-member", "two")]);
    assert!(service
        .apply_model_batch(&project(), &actor, invalid, &request)
        .await
        .is_err());
    assert_eq!(snapshot(&service), before);
    let mut missing_dependency = specs.clone();
    missing_dependency[1].dependencies = vec!["other-project-task".into()];
    let invalid = batch(
        &seen,
        "batch-dispatch",
        TeamBatch::Dispatch(missing_dependency),
    );
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, invalid, &request)
            .await,
        Err(TeamError::Invalid(_))
    ));
    assert_eq!(snapshot(&service), before);
    service
        .store
        .read(|state| {
            let team = state.active(&project()).unwrap();
            assert!(!team.notice_enabled);
            assert!(team.lead_notices.is_empty());
            Ok(())
        })
        .unwrap();
    let receipt = service
        .apply_model_batch(&project(), &actor, correct.clone(), &request)
        .await
        .unwrap();
    assert_eq!(receipt.revision, before.revision + 2);
    assert_eq!(receipt.object_ids.len(), 2);
    let after = snapshot(&service);
    for (id, spec) in receipt.object_ids.iter().zip(&specs) {
        assert_eq!(after.tasks[id].spec, *spec);
        assert_eq!(after.tasks[id].state, TaskState::Queued);
    }
    drop(service);
    let service = open(dir.path(), &sessions, None);
    service
        .store
        .read(|state| {
            let team = state.active(&project()).unwrap();
            assert!(team.notice_enabled);
            assert_eq!(
                team.lead_notices,
                BTreeMap::from([(old_task.clone(), before.tasks[&old_task].changed_at)])
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        service
            .apply_model_batch(&project(), &actor, correct.clone(), &request)
            .await
            .unwrap(),
        receipt
    );
    let mut changed = correct;
    changed.action = TeamBatch::Dispatch(vec![specs[1].clone(), specs[0].clone()]);
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, changed, &request)
            .await,
        Err(TeamError::Conflict(_))
    ));
    assert_eq!(snapshot(&service), after);
}

#[tokio::test]
async fn batch_dispatch_checks_current_lead_project_and_member_revision() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path(), &Arc::new(Sessions::default()), None);
    activate(&service).await;
    let member = add(&service, "member").await;
    let actor = lead(&service);
    let seen = snapshot(&service);
    let correct = batch(
        &seen,
        "batch-dispatch",
        TeamBatch::Dispatch(vec![analysis_spec(&member, "one")]),
    );
    let request = serde_json::json!([seen.id, "dispatch_team_task", {}]);
    let forged = TeamActor::Lead(RoleBinding {
        epoch: seen.lead.epoch + 1,
        ..seen.lead.clone()
    });
    assert!(matches!(
        service
            .apply_model_batch(&project(), &forged, correct.clone(), &request)
            .await,
        Err(TeamError::Denied(_))
    ));
    let other = ProjectKey {
        repo_identity: "other".into(),
        ..project()
    };
    assert!(matches!(
        service
            .apply_model_batch(&other, &actor, correct.clone(), &request)
            .await,
        Err(TeamError::NotFound(_))
    ));
    let mut wrong_team = correct.clone();
    wrong_team.expected_team_id = "former-team".into();
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, wrong_team, &request)
            .await,
        Err(TeamError::Conflict("team ID"))
    ));
    let mut future = correct.clone();
    future.expected_revision += 1;
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, future, &request)
            .await,
        Err(TeamError::Conflict(_))
    ));
    apply(
        &service,
        user(),
        "edit",
        TeamAction::EditMember {
            member_id: member,
            name: "member".into(),
            responsibility: "changed".into(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, correct, &request)
            .await,
        Err(TeamError::Conflict("dispatch member changed"))
    ));
    assert!(snapshot(&service).tasks.is_empty());
}

#[tokio::test]
async fn batch_review_checks_each_delivery_and_keeps_code_user_approval() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(
        dir.path(),
        &Arc::new(Sessions::default()),
        Some(Arc::new(Git::default())),
    );
    activate(&service).await;
    let first = add(&service, "first").await;
    let second = add(&service, "second").await;
    let analysis = dispatch(
        &service,
        &first,
        "analysis",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    let code = dispatch(&service, &second, "code", TaskKind::Code, "src", vec![])
        .await
        .unwrap();
    drive(&service).await;
    deliver(
        &service,
        &analysis,
        "analysis delivery",
        evidence("analysis"),
    )
    .await;
    deliver(&service, &code, "code delivery", evidence("code")).await;
    let actor = lead(&service);
    let seen = snapshot(&service);
    dispatch(
        &service,
        &first,
        "unrelated",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    drive(&service).await;
    let before = snapshot(&service);
    let items = [analysis.clone(), code.clone()].map(|task_id| TaskReview {
        version: seen.tasks[&task_id].deliveries[0].version,
        task_id,
        decision: ReviewDecision {
            passed: true,
            note: "checked".into(),
        },
    });
    let request = serde_json::json!([seen.id, "review_team_task", {"reviews": items}]);
    let mut wrong = items.clone();
    wrong[1].version += 1;
    let invalid = batch(&seen, "review", TeamBatch::Review(wrong.to_vec()));
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, invalid, &request)
            .await,
        Err(TeamError::Conflict("delivery version"))
    ));
    let duplicate = batch(
        &seen,
        "review",
        TeamBatch::Review(vec![items[0].clone(), items[0].clone()]),
    );
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, duplicate, &request)
            .await,
        Err(TeamError::Invalid(_))
    ));
    assert_eq!(snapshot(&service), before);
    let valid = batch(&seen, "review", TeamBatch::Review(items.to_vec()));
    let receipt = service
        .apply_model_batch(&project(), &actor, valid.clone(), &request)
        .await
        .unwrap();
    assert_eq!(receipt.object_ids, vec![analysis.clone(), code.clone()]);
    let after = snapshot(&service);
    assert_eq!(after.tasks[&analysis].state, TaskState::Completed);
    assert_eq!(after.tasks[&code].state, TaskState::AwaitingUser);
    assert!(after.tasks[&code].deliveries[0].approval.is_none());
    assert_eq!(
        service
            .apply_model_batch(&project(), &actor, valid, &request)
            .await
            .unwrap(),
        receipt
    );
    let stale = batch(&seen, "new-review", TeamBatch::Review(items.to_vec()));
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, stale, &request)
            .await,
        Err(TeamError::Conflict("review task changed"))
    ));
}

#[tokio::test]
async fn batch_singleton_replays_legacy_native_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let member = add(&service, "member").await;
    let seen = snapshot(&service);
    let actor = lead(&service);
    let old_task = dispatch(&service, &member, "old", TaskKind::Analysis, "src", vec![])
        .await
        .unwrap();
    drive(&service).await;
    let old_changed_at = snapshot(&service).tasks[&old_task].changed_at;
    let spec = analysis_spec(&member, "one");
    let request = serde_json::json!([seen.id, "dispatch_team_task", {"memberId": member}]);
    let legacy = service
        .apply_model(
            &project(),
            &actor,
            Mutation {
                operation_id: "legacy-dispatch".into(),
                expected_team_id: Some(seen.id.clone()),
                expected_revision: seen.revision,
                action: TeamAction::Dispatch { spec: spec.clone() },
            },
            &request,
        )
        .await
        .unwrap();
    service
        .store
        .read(|state| {
            let team = state.active(&project()).unwrap();
            assert!(team.notice_enabled);
            assert_eq!(
                team.lead_notices,
                BTreeMap::from([(old_task, old_changed_at)])
            );
            Ok(())
        })
        .unwrap();
    drop(service);
    // Drop the newer fields to emulate the old schema-v1 JSON.
    let db = rusqlite::Connection::open(dir.path().join("teams.sqlite3")).unwrap();
    let prefix = format!("$.teams.\"{}\"", seen.id);
    db.execute(
        "UPDATE team_snapshot SET contents = json_remove(contents, ?1, ?2, ?3)",
        [
            format!("{prefix}.member_revisions"),
            format!("{prefix}.lead_notices"),
            format!("{prefix}.notice_enabled"),
        ],
    )
    .unwrap();
    drop(db);
    let service = open(dir.path(), &sessions, None);
    let request_batch = batch(&seen, "legacy-dispatch", TeamBatch::Dispatch(vec![spec]));
    let receipt = service
        .apply_model_batch(&project(), &actor, request_batch.clone(), &request)
        .await
        .unwrap();
    let mut changed = request_batch;
    changed.action = TeamBatch::Dispatch(vec![analysis_spec(&member, "different objective")]);
    assert!(matches!(
        service
            .apply_model_batch(&project(), &actor, changed, &request)
            .await,
        Err(TeamError::Conflict("operation ID already used"))
    ));
    assert_eq!(receipt.object_ids, vec![legacy.object_id.unwrap()]);
    assert_eq!(receipt.revision, legacy.revision);
    assert_eq!(snapshot(&service).tasks.len(), 2);
    service
        .store
        .read(|state| {
            let team = state.active(&project()).unwrap();
            assert!(!team.notice_enabled);
            assert!(team.lead_notices.is_empty());
            assert!(team.lead_wake.is_none());
            Ok(())
        })
        .unwrap();
}

fn member_status(service: &TeamService, member: &str) -> TeamMemberState {
    service
        .view(&project(), Some("lead"))
        .unwrap()
        .member_rows
        .into_iter()
        .find(|row| row.member.id == member)
        .unwrap()
        .state
}

#[tokio::test]
async fn member_status_uses_dispatch_not_latest_report_or_historical_approval() {
    use TeamMemberState as Status;
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let git = Arc::new(Git::default());
    let service = open(dir.path(), &sessions, Some(git.clone()));
    activate(&service).await;
    let member = add(&service, "developer").await;
    let old = dispatch(&service, &member, "old", TaskKind::Code, "src", vec![])
        .await
        .unwrap();
    drive(&service).await;
    deliver(&service, &old, "old-report", evidence("old")).await;
    assert_eq!(member_status(&service, &member), Status::TechnicalReview);

    let next = batch(
        &snapshot(&service),
        "batch",
        TeamBatch::Dispatch(vec![
            analysis_spec(&member, "one"),
            analysis_spec(&member, "two"),
        ]),
    );
    let ids = service
        .apply_model_batch(&project(), &lead(&service), next, &serde_json::json!({}))
        .await
        .unwrap()
        .object_ids;
    assert_eq!(member_status(&service, &member), Status::Queued);
    drive(&service).await;
    assert_eq!(member_status(&service, &member), Status::Working);
    deliver(&service, &ids[0], "one-report", evidence("one")).await;
    assert_eq!(member_status(&service, &member), Status::Working);
    deliver(&service, &ids[1], "two-report", evidence("two")).await;
    review(&service, &ids[1], 1, "two-review", true).await;
    assert_eq!(member_status(&service, &member), Status::TechnicalReview);
    review(&service, &ids[0], 1, "one-review", true).await;
    assert_eq!(member_status(&service, &member), Status::Idle);

    // A late approval is still actionable in the full task list, not a new assignment.
    review(&service, &old, 1, "late-review", true).await;
    drop(service);
    let service = open(dir.path(), &sessions, Some(git));
    assert_eq!(member_status(&service, &member), Status::Idle);
    let projection = service.view(&project(), Some("lead")).unwrap();
    assert_eq!(projection.pending_user_count, 1);
    assert_eq!(
        projection.team.unwrap().tasks[&old].state,
        TaskState::AwaitingUser
    );
}

#[tokio::test]
async fn rework_revises_original_constraints_and_stops_only_unchanged_rejections() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, None);
    activate(&service).await;
    let member = add(&service, "analyst").await;
    let task = dispatch(
        &service,
        &member,
        "dispatch",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    drive(&service).await;
    let mut result = evidence("same");
    for version in 1..=3 {
        if version == 2 {
            result.checks.push("additional verification".into());
        }
        deliver(
            &service,
            &task,
            &format!("deliver-{version}"),
            result.clone(),
        )
        .await;
        apply(
            &service,
            lead(&service),
            &format!("review-{version}"),
            TeamAction::Review {
                task_id: task.clone(),
                version,
                decision: ReviewDecision {
                    passed: false,
                    note: "至少15条".into(),
                },
            },
        )
        .await
        .unwrap();
        drive(&service).await;
        let mut retry = snapshot(&service).tasks[&task].clone();
        if version == 3 {
            assert_eq!(retry.state, TaskState::Blocked);
            assert!(retry.note.unwrap().contains("v2 与 v3"));
            break;
        }
        assert_eq!(retry.state, TaskState::Running);
        retry.spec.checks = vec!["严格3条".into()];
        let text = turns::assignment_message(&retry).unwrap();
        assert!(
            text.contains("严格3条")
                && text.contains("至少15条")
                && text.contains("仅在不冲突时保留")
        );
        let card = turns::assignment_card(&retry);
        assert_eq!(card["revision"]["version"], version);
        assert_eq!(card["revision"]["source"], "lead");
        assert_eq!(card["attempt"], version + 1);
        retry.deliveries.last_mut().unwrap().version = version + 1;
        assert!(turns::assignment_message(&retry).is_err());
        retry.deliveries.last_mut().unwrap().version = version;
        retry.deliveries.last_mut().unwrap().review = None;
        assert!(turns::assignment_message(&retry).is_err());
    }
    let other = dispatch(
        &service,
        &member,
        "other",
        TaskKind::Analysis,
        "src",
        vec![],
    )
    .await
    .unwrap();
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&other].state, TaskState::Running);
}

#[tokio::test]
async fn candidate_confirmation_is_one_durable_receipt_without_git_authority() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let git = Arc::new(Git::default());
    let service = open(dir.path(), &sessions, Some(git.clone()));
    activate(&service).await;
    let mut versions = BTreeMap::new();
    for name in ["frontend", "backend"] {
        let member = add(&service, &format!("member-{name}")).await;
        let id = dispatch(&service, &member, name, TaskKind::Code, name, vec![])
            .await
            .unwrap();
        drive(&service).await;
        deliver(&service, &id, &format!("seal-{name}"), evidence(name)).await;
        review(&service, &id, 1, &format!("review-{name}"), true).await;
        versions.insert(id, 1);
    }
    let digest = "a".repeat(64);
    let action = |inputs: &BTreeMap<String, u64>, digest: &str| TeamAction::AcceptCandidate {
        versions: inputs.clone(),
        candidate_digest: digest.into(),
    };
    let before = snapshot(&service);
    let mut stale = versions.clone();
    *stale.values_mut().last().unwrap() = 2;
    let mut single = versions.clone();
    single.pop_last();
    for (actor, invalid) in [
        (lead(&service), action(&versions, &digest)),
        (user(), action(&versions, "bad")),
        (user(), action(&single, &digest)),
        (user(), action(&stale, &digest)),
    ] {
        assert!(apply(&service, actor, "confirm", invalid).await.is_err());
        assert_eq!(snapshot(&service), before);
    }
    let request = mutation(&service, "confirm", action(&versions, &digest));
    let receipt = service
        .apply(&project(), &user(), request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.object_id.as_ref(), Some(&digest));
    assert_eq!(receipt.revision, before.revision + 1);
    service
        .store
        .read(|state| {
            let saved = &state.receipts["confirm"];
            assert_eq!(
                saved.request[2]["action"]["versions"],
                serde_json::json!(versions)
            );
            assert_eq!(saved.request[2]["action"]["candidateDigest"], digest);
            Ok(())
        })
        .unwrap();
    drop(service);
    let service = open(dir.path(), &sessions, Some(git.clone()));
    assert_eq!(
        service
            .apply(&project(), &user(), request.clone())
            .await
            .unwrap(),
        receipt
    );
    for changed in [action(&stale, &digest), action(&versions, &"b".repeat(64))] {
        let replay = Mutation {
            action: changed,
            ..request.clone()
        };
        assert!(matches!(
            service.apply(&project(), &user(), replay).await,
            Err(TeamError::Conflict("operation ID already used"))
        ));
    }
    drive(&service).await;
    let after = snapshot(&service);
    assert_eq!(after.revision, receipt.revision);
    assert_eq!(after.tasks, before.tasks);
    assert!(after
        .tasks
        .values()
        .all(|t| t.state == TaskState::AwaitingUser
            && t.deliveries.last().unwrap().approval.is_none()));
    assert!(git.commits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pinned_reviewed_code_allows_read_only_validation_but_rejection_expires_it() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, Some(Arc::new(Git::default())));
    activate(&service).await;
    let author = add(&service, "author").await;
    let reader = add(&service, "reader").await;
    let code = dispatch(&service, &author, "code", TaskKind::Code, "src", vec![])
        .await
        .unwrap();
    let pin = format!("{code}@1");
    for (op, kind, key) in [
        ("write", TaskKind::Code, pin.clone()),
        ("future", TaskKind::Analysis, format!("{code}@2")),
        ("zero", TaskKind::Analysis, format!("{code}@0")),
        ("foreign", TaskKind::Analysis, "foreign@1".into()),
    ] {
        assert!(dispatch(&service, &reader, op, kind, "tests", vec![key])
            .await
            .is_err());
    }
    let check = dispatch(
        &service,
        &reader,
        "check",
        TaskKind::Analysis,
        "src",
        vec![pin.clone()],
    )
    .await
    .unwrap();
    let plain = dispatch(
        &service,
        &reader,
        "plain",
        TaskKind::Analysis,
        "src",
        vec![code.clone()],
    )
    .await
    .unwrap();
    drive(&service).await;
    deliver(&service, &code, "seal", evidence("v1")).await;
    assert_eq!(snapshot(&service).tasks[&check].state, TaskState::Queued);
    review(&service, &code, 1, "pass", true).await;
    drive(&service).await;
    assert_eq!(
        snapshot(&service).tasks[&code].state,
        TaskState::AwaitingUser
    );
    assert_eq!(snapshot(&service).tasks[&check].state, TaskState::Running);
    assert!(matches!(
        apply(
            &service,
            user(),
            "premature-accept",
            TeamAction::Accept {
                task_id: code.clone(),
                version: 1,
                source_digest: "v1".into(),
                artifact_digest: Some("artifact-digest".into()),
            },
        )
        .await,
        Err(TeamError::Conflict("candidate verification is pending"))
    ));
    deliver(&service, &check, "proof", evidence("v1-proof")).await;
    let descendant = dispatch(
        &service,
        &author,
        "after-check",
        TaskKind::Code,
        "docs",
        vec![check.clone()],
    )
    .await
    .unwrap();
    review(&service, &check, 1, "checked", true).await;
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&plain].state, TaskState::Queued);
    assert_eq!(
        snapshot(&service).tasks[&descendant].state,
        TaskState::Queued
    );
    let live = dispatch(
        &service,
        &reader,
        "live",
        TaskKind::Analysis,
        "src",
        vec![pin.clone()],
    )
    .await
    .unwrap();
    drive(&service).await;
    let (_, attempt) = actor_and_task(&service, &live);
    apply(
        &service,
        user(),
        "reject",
        TeamAction::Reject {
            task_id: code.clone(),
            version: 1,
            feedback: "fix location".into(),
        },
    )
    .await
    .unwrap();
    let view = snapshot(&service);
    assert_eq!(view.tasks[&check].state, TaskState::Blocked);
    assert_eq!(view.tasks[&descendant].state, TaskState::Blocked);
    assert!(view.tasks[&descendant].worktree.is_none());
    assert_eq!(view.tasks[&live].state, TaskState::Cancelling);
    assert!(service
        .execution(
            &project(),
            &view.members[&reader].binding,
            attempt.turn_id.as_deref().unwrap()
        )
        .is_err());
    assert!(dispatch(
        &service,
        &reader,
        "stale",
        TaskKind::Analysis,
        "src",
        vec![pin]
    )
    .await
    .is_err());
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&live].state, TaskState::Cancelled);
    apply(
        &service,
        user(),
        "cancel",
        TeamAction::Cancel {
            task_id: code,
            reason: "stop".into(),
        },
    )
    .await
    .unwrap();
    drive(&service).await;
    assert_eq!(snapshot(&service).tasks[&plain].state, TaskState::Blocked);
}

#[tokio::test]
async fn failed_admission_pauses_only_the_reserved_attempt_and_keeps_the_tree() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(Sessions::default());
    let service = open(dir.path(), &sessions, Some(Arc::new(Git::default())));
    activate(&service).await;
    let member = add(&service, "developer").await;
    let id = dispatch(&service, &member, "write", TaskKind::Code, "src", vec![])
        .await
        .unwrap();
    assert!(service.drive(&project()).await.unwrap());
    let view = snapshot(&service);
    let turn = view.tasks[&id].turn_id.as_deref().unwrap();
    let run = service
        .execution(&project(), &view.members[&member].binding, turn)
        .unwrap();
    let missing = TeamError::Invalid("missing rework feedback");
    service.block_unadmitted(&run, &missing).unwrap();
    drive(&service).await;
    let state = snapshot(&service);
    let blocked = &state.tasks[&id];
    assert_eq!(blocked.state, TaskState::Blocked);
    assert!(blocked.turn_id.is_none());
    assert!(blocked
        .note
        .as_deref()
        .unwrap()
        .contains("missing rework feedback"));
    assert!(sessions.starts.lock().unwrap().is_empty());
    apply(
        &service,
        lead(&service),
        "resume",
        TeamAction::Resume {
            task_id: id.clone(),
        },
    )
    .await
    .unwrap();
    drive(&service).await;
    assert!(service.block_unadmitted(&run, &missing).is_err());
    let state = snapshot(&service);
    assert_eq!(state.tasks[&id].state, TaskState::Running);
    assert_eq!(state.tasks[&id].attempt, 2);
    assert_eq!(state.tasks[&id].worktree, run.task.worktree);
}
