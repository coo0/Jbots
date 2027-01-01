use super::*;
use crate::agentic::goal_mode::thread_goal_patch;
use serde_json::json;

fn fixture() -> Mission {
    serde_json::from_value(json!({
        "schemaVersion":1,"missionId":"mission","sessionId":"session", "revision":1,"planVersion":1,
        "objective":"Validate the configuration, add a test, update docs", "mode":"confirm",
        "sources":[{"path":"requirements.md"}], "createOperationId":"create", "planningTurnId":"plan-turn",
        "step":"awaiting_approval", "acceptedTasks":[], "acceptedPhases":[], "operations":{}, "evidence":[],
        "plan":{
            "requirements":[{"id":"req","sourceRef":"requirements.md","locator":"1-3","text":"Validate configuration, test it, document it","acceptance":"All three changes reviewed"}],
            "phases":[
                {"id":"first","title":"Implement","tasks":[{"id":"config","title":"Configuration","requirementIds":["req"],"checks":[{"id":"config-review","kind":"review","acceptance":"Review validation code"}]}],"checks":[{"id":"first-review","kind":"review","acceptance":"Configuration integration review"}]},
                {"id":"second","title":"Verify","dependsOn":["first"],"tasks":[
                    {"id":"test","title":"Regression test","dependsOn":["config"],"requirementIds":["req"],"checks":[{"id":"test-confirm","kind":"executable","acceptance":"Check the named test passed"}]},
                    {"id":"docs","title":"Documentation","dependsOn":["test"],"requirementIds":["req"],"checks":[{"id":"docs-review","kind":"review","acceptance":"Review the documentation"}]}],"checks":[{"id":"second-review","kind":"review","acceptance":"Review tests and documentation together"}]}
            ],
            "finalChecks":[{"id":"final-review","kind":"review","acceptance":"Reconcile all source requirements"},{"id":"human","kind":"manual","acceptance":"Confirm delivered version"}]
        }
    })).unwrap()
}

fn verify(record: &mut Mission, id: &str, kind: EvidenceKind) {
    record.evidence.push(MissionEvidence {
        check_id: id.to_owned(),
        kind,
        summary: "Fixture receipt".into(),
        artifact_ref: Some("requirements.md".into()),
        artifact_version: Some(hex::encode([1; 32])),
        turn_id: Some("current-turn".into()),
        tool_call_id: Some("read-call".into()),
        checked_at: 1,
    });
}

#[test]
fn mission_three_tasks_require_phase_reviews_and_final_user_acceptance() {
    let mut record = fixture();
    record
        .plan
        .as_ref()
        .unwrap()
        .validate(&record.sources)
        .unwrap();
    let goal = approve(&mut record, None).unwrap();
    let expected = [
        (
            MissionStep::ExecuteTask,
            "config-review",
            EvidenceKind::ModelReview,
        ),
        (
            MissionStep::ReviewPhase,
            "first-review",
            EvidenceKind::ModelReview,
        ),
        (
            MissionStep::ExecuteTask,
            "test-confirm",
            EvidenceKind::UserConfirmation,
        ),
        (
            MissionStep::ExecuteTask,
            "docs-review",
            EvidenceKind::ModelReview,
        ),
        (
            MissionStep::ReviewPhase,
            "second-review",
            EvidenceKind::ModelReview,
        ),
    ];
    for (step, check, kind) in expected {
        assert_eq!(record.step, step);
        assert!(accept_current(&mut record).is_err());
        if kind == EvidenceKind::UserConfirmation {
            assert!(!record.awaiting_user_verification());
            submit_current_for_acceptance(&mut record).unwrap();
            assert!(record.awaiting_user_verification());
        }
        let wrong_kind = match kind {
            EvidenceKind::ModelReview => EvidenceKind::UserConfirmation,
            EvidenceKind::UserConfirmation => EvidenceKind::ModelReview,
        };
        verify(&mut record, check, wrong_kind);
        assert!(accept_current(&mut record).is_err());
        assert!(record.evidence.pop().is_some());
        verify(&mut record, check, kind);
        accept_current(&mut record).unwrap();
    }
    assert_eq!(record.accepted_tasks.len(), 3);
    assert_eq!(record.accepted_phases.len(), 2);
    assert_eq!(record.step, MissionStep::ReviewFinal);
    verify(&mut record, "final-review", EvidenceKind::ModelReview);
    assert!(!record.awaiting_user_verification());
    assert!(accept_current(&mut record).is_err());
    record.final_review_confirmable = true;
    assert!(record.awaiting_user_verification());
    verify(&mut record, "human", EvidenceKind::UserConfirmation);
    accept_current(&mut record).unwrap();
    assert_eq!(record.step, MissionStep::Delivered);
    assert_eq!(record.goal_id.as_deref(), Some(goal.goal_id.as_str()));
}

#[test]
fn mission_rejects_stale_operations_and_preserves_unknown_records() {
    let mut record = fixture();
    assert!(record.verify_operation("approve", 1).unwrap());
    record.commit_operation("approve".into());
    assert!(!record.verify_operation("approve", 1).unwrap());
    assert!(record.verify_operation("approve", 2).is_err());
    assert!(record.verify_operation("other", 1).is_err());
    let mut metadata = json!({(KEY): record});
    assert_eq!(
        load(Some(&metadata), "session").unwrap().unwrap().revision,
        2
    );
    metadata[KEY]["schemaVersion"] = 2.into();
    assert!(load(Some(&metadata), "session").is_err());
    assert_eq!(metadata[KEY]["schemaVersion"].as_u64(), Some(2));
}

#[test]
fn mission_goal_guard_rejects_completion_replacement_and_clear() {
    let mut record = fixture();
    let goal = approve(&mut record, None).unwrap();
    let mut metadata = thread_goal_patch(&goal);
    metadata[KEY] = serde_json::to_value(&record).unwrap();
    let mut next = goal.clone();
    next.status = ThreadGoalStatus::Complete;
    assert!(guard_goal_write(Some(&metadata), "session", Some(&next)).is_err());
    next.status = ThreadGoalStatus::Paused;
    assert!(guard_goal_write(Some(&metadata), "session", Some(&next)).is_ok());
    next.objective.push_str(" altered");
    assert!(guard_goal_write(Some(&metadata), "session", Some(&next)).is_err());
    assert!(guard_goal_write(Some(&metadata), "session", None).is_err());
    assert!(guard_goal_write(None, "session", Some(&next)).is_ok());
}

#[test]
fn mission_reviews_reject_missing_stale_or_changed_read_receipts() {
    let mut record = fixture();
    approve(&mut record, None).unwrap();
    verify(&mut record, "config-review", EvidenceKind::ModelReview);
    let mut reads = std::collections::BTreeMap::new();
    assert!(verify_step_reads(&record, "current-turn", &reads).is_err());
    reads.insert(
        "read-call".into(),
        ReadReceipt {
            path: "requirements.md".into(),
            digest: [1; 32],
            full: true,
        },
    );
    assert!(verify_step_reads(&record, "old-turn", &reads).is_err());
    assert!(verify_step_reads(&record, "current-turn", &reads).is_ok());
    record.source_digests = source_digests(&record, &reads).unwrap();
    reads.insert(
        "different-version".into(),
        ReadReceipt {
            path: "requirements.md".into(),
            digest: [2; 32],
            full: true,
        },
    );
    assert!(source_digests(&record, &reads).is_err());
    reads.get_mut("read-call").unwrap().digest = [2; 32];
    assert!(verify_step_reads(&record, "current-turn", &reads).is_err());
}

#[test]
fn mission_rejects_empty_plan_uncovered_requirements_and_cyclic_dependencies() {
    let record = fixture();
    let mut empty = record.plan.clone().unwrap();
    empty.phases.clear();
    assert!(empty.validate(&record.sources).is_err());

    let mut cyclic = record.plan.clone().unwrap();
    cyclic.phases[0].depends_on.push("second".into());
    assert!(cyclic.validate(&record.sources).is_err());

    let mut uncovered = record.plan.unwrap();
    let mut requirement = uncovered.requirements[0].clone();
    requirement.id = "uncovered".into();
    uncovered.requirements.push(requirement);
    assert!(uncovered.validate(&record.sources).is_err());
}

#[tokio::test]
async fn mission_failed_metadata_write_does_not_bind_goal_or_consume_revision() {
    let (coordinator, manager) = super::super::test_support::test_persistent_coordinator();
    let workspace = tempfile::tempdir().unwrap();
    crate::service::workspace::legacy_compat::register_local_fixture_blocking(workspace.path());
    let session = manager
        .create_session(
            "Mission fixture".into(),
            "Standard".into(),
            SessionConfig {
                workspace_path: Some(workspace.path().to_string_lossy().into_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &session.session_id;
    let storage = manager.effective_session_storage_path(id).await.unwrap();
    let mut record = fixture();
    record.session_id = id.clone();
    coordinator
        .save_mission(&storage, &record, None, None)
        .await
        .unwrap();
    let goal = approve(&mut record, None).unwrap();
    record.commit_operation("approve".into());
    manager
        .persistence_manager()
        .fail_next_session_metadata_write_for_test(id);
    assert!(coordinator
        .save_mission(
            &storage,
            &record,
            Some(thread_goal_patch(&goal)),
            Some((&record.mission_id, 1))
        )
        .await
        .is_err());
    let (stored, bound) = coordinator.mission_snapshot(id, &storage).await.unwrap();
    let stored = stored.unwrap();
    assert_eq!(stored.revision, 1);
    assert_eq!(stored.step, MissionStep::AwaitingApproval);
    assert!(!stored.operations.contains_key("approve"));
    assert!(bound.is_none());
    coordinator
        .save_mission(
            &storage,
            &record,
            Some(thread_goal_patch(&goal)),
            Some((&record.mission_id, 1)),
        )
        .await
        .unwrap();
    let (stored, bound) = coordinator.mission_snapshot(id, &storage).await.unwrap();
    assert_eq!(stored.unwrap().revision, 2);
    assert_eq!(bound.unwrap().goal_id, goal.goal_id);

    let mut premature_completion = goal.clone();
    premature_completion.status = ThreadGoalStatus::Complete;
    assert!(coordinator
        .thread_goal_store()
        .persist_thread_goal(id, &storage, Some(premature_completion))
        .await
        .is_err());
    assert!(coordinator
        .thread_goal_store()
        .clear_thread_goal(id, &storage)
        .await
        .is_err());
    let (stored, bound) = coordinator.mission_snapshot(id, &storage).await.unwrap();
    assert_eq!(stored.unwrap().revision, 2);
    assert_eq!(bound.unwrap(), goal);
}

#[tokio::test]
#[ignore = "run explicitly with OPENBITFUN_PRODUCT_ID=jbots"]
async fn mission_goal_scheduler_two_phases_three_tasks_recovery_and_approval() {
    run_goal_lifecycle(true).await;
}

#[tokio::test]
#[ignore = "run explicitly with OPENBITFUN_PRODUCT_ID=jbots"]
async fn mission_review_only_completes_the_bound_goal_without_manual_acceptance() {
    run_goal_lifecycle(false).await;
}

fn review_workspace(root: &Path) -> (crate::agentic::tools::ToolUseContext, [u8; 32]) {
    use sha2::{Digest, Sha256};
    let content = b"requirements";
    std::fs::write(root.join("requirements.md"), content).unwrap();
    let context = crate::agentic::tools::ToolUseContext::for_tool_listing(
        Some(crate::agentic::WorkspaceBinding::new(None, root.to_owned())),
        None,
    );
    (context, Sha256::digest(content).into())
}

async fn run_goal_lifecycle(final_manual: bool) {
    assert!(mission_supported());
    let (coordinator, manager) = super::super::test_support::test_persistent_coordinator();
    let coordinator = Arc::new(coordinator);
    let scheduler = DialogScheduler::new(coordinator.clone(), manager.clone());
    coordinator.bind_dialog_scheduler(&scheduler);
    let workspace = tempfile::tempdir().unwrap();
    let (tool_context, source_digest) = review_workspace(workspace.path());
    crate::service::workspace::legacy_compat::register_local_fixture_blocking(workspace.path());
    let session = manager
        .create_session(
            "Mission lifecycle".into(),
            "Standard".into(),
            SessionConfig {
                workspace_path: Some(workspace.path().to_string_lossy().into_owned()),
                enable_tools: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &session.session_id;
    let storage = manager.effective_session_storage_path(id).await.unwrap();
    let mut record = fixture();
    if !final_manual {
        record.plan.as_mut().unwrap().final_checks.truncate(1);
    }
    record.session_id = id.clone();
    record.peer_device_control = true;
    record
        .source_digests
        .insert("requirements.md".into(), source_digest);
    coordinator
        .save_mission(&storage, &record, None, None)
        .await
        .unwrap();
    let request = |revision, operation: &str, action, check: Option<&str>| ControlMissionRequest {
        session_id: id.clone(),
        mission_id: record.mission_id.clone(),
        expected_revision: revision,
        operation_id: operation.into(),
        action,
        check_id: check.map(str::to_owned),
        summary: check.map(|_| "Verified the named check".to_owned()),
        plan: None,
    };
    let control = |request| coordinator.control_session_mission(request);
    let mut adjust = request(1, "adjust", MissionAction::Adjust, None);
    let mut revised = record.plan.clone().unwrap();
    revised.phases[0].title = "Implement updated draft".into();
    adjust.plan = Some(revised);
    let adjusted = control(adjust.clone()).await.unwrap();
    assert_eq!((adjusted.revision, adjusted.plan_version), (2, 2));
    assert!(adjusted.goal_id.is_none());
    assert_eq!(control(adjust).await.unwrap().revision, adjusted.revision);
    assert!(
        control(request(1, "stale-approve", MissionAction::Approve, None))
            .await
            .is_err()
    );
    let draft = coordinator
        .get_session_mission(GetMissionRequest {
            session_id: id.clone(),
            phase_id: None,
            task_id: None,
            known_revision: None,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        draft.draft_plan.unwrap().phases[0].title,
        "Implement updated draft"
    );
    let approve_request = request(adjusted.revision, "approve", MissionAction::Approve, None);
    let mut view = control(approve_request.clone()).await.unwrap();
    assert!(view.draft_plan.is_none());
    assert_eq!(view.plan_version, adjusted.plan_version);
    let goal_id = view.goal_id.clone().unwrap();
    assert_eq!(
        control(approve_request).await.unwrap().revision,
        view.revision
    );
    assert!(control(request(
        view.revision,
        "approve-again",
        MissionAction::Approve,
        None
    ))
    .await
    .is_err());
    let snapshot = || coordinator.mission_snapshot(id, &storage);
    let (stored, goal) = snapshot().await.unwrap();
    let stored = stored.unwrap();
    let mut run_generation = stored.run_generation;
    assert_ne!(run_generation, 0);
    let mut next = mission_kickoff_plan(&stored, &goal.unwrap());
    let settle = |turn: &'static str, completed, metadata: Option<Value>| {
        let coordinator = &coordinator;
        async move {
            coordinator
                .prepare_goal_continuation_after_turn(
                    id,
                    turn,
                    "Mission work",
                    metadata.as_ref(),
                    completed,
                )
                .await
        }
    };
    let update = |revision, turn: &'static str, call: &'static str, action| {
        coordinator.update_mission_from_model(
            id,
            turn,
            call,
            ModelUpdate {
                mission_id: record.mission_id.clone(),
                expected_revision: revision,
                action,
            },
            &tool_context,
        )
    };
    let expect_review = |check: &str| ModelAction::RecordEvidence {
        check_id: check.to_owned(),
        read_tool_call_id: "read".into(),
        summary: "Reviewed the artifact".into(),
    };
    for (turn, check, action) in [
        ("config", "config-review", ModelAction::SubmitTask),
        ("phase-one", "first-review", ModelAction::ReviewPhase),
        ("test", "test-confirm", ModelAction::SubmitTask),
        ("docs", "docs-review", ModelAction::SubmitTask),
        ("phase-two", "second-review", ModelAction::ReviewPhase),
        ("final", "final-review", ModelAction::ReviewFinal),
    ] {
        assert_eq!(
            next.user_message_metadata[mission::RUN_GENERATION_KEY].as_u64(),
            Some(run_generation)
        );
        assert!(coordinator
            .thread_goal_continuation_is_current(id, &next.user_message_metadata)
            .await
            .unwrap());
        assert_eq!(
            next.user_message_metadata[TOOL_CONTEXT_PEER_DEVICE_CONTROL_KEY],
            true
        );
        assert!(next
            .prepended_reminders
            .iter()
            .any(|text| text.contains("update_mission")));
        assert!(next
            .prepended_reminders
            .iter()
            .all(|text| !text.contains("update_goal")));
        let scope = coordinator
            .mission_turn_scope(
                &session,
                Some(turn),
                Some(&next.user_message_metadata),
                DialogTriggerSource::AgentSession,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!((scope.0, scope.2), ("execution", true));
        let goal = snapshot().await.unwrap().1.unwrap();
        assert_eq!(goal.goal_id, goal_id);
        coordinator
            .thread_goal_runtime(id)
            .mark_turn_started(turn, Some(&goal));
        manager
            .update_session_state(
                id,
                SessionState::Processing {
                    current_turn_id: turn.into(),
                    phase: ProcessingPhase::ToolCalling,
                },
            )
            .await
            .unwrap();
        let seed_read = |digest| {
            mission::seed_read_receipt(
                id,
                turn,
                "read",
                ReadReceipt {
                    path: "requirements.md".into(),
                    digest,
                    full: true,
                },
            );
        };
        if turn == "final" {
            seed_read([2; 32]);
            assert!(
                update(view.revision, turn, "changed-source", expect_review(check))
                    .await
                    .is_err()
            );
        }
        seed_read(source_digest);
        let revision = view.revision;
        let evidence = update(revision, turn, "evidence", expect_review(check)).await;
        if turn == "test" {
            // Executable checks cannot be satisfied by a model's successful Read.
            assert!(evidence.is_err());
        } else {
            view = evidence.unwrap();
            assert_eq!(
                update(revision, turn, "evidence", expect_review(check))
                    .await
                    .unwrap()
                    .revision,
                view.revision
            );
        }
        view = update(view.revision, turn, "submit", action).await.unwrap();
        manager
            .update_session_state(id, SessionState::Idle)
            .await
            .unwrap();
        let continuation = settle(
            turn,
            turn != "test",
            Some(next.user_message_metadata.clone()),
        )
        .await
        .unwrap();
        assert!(mission::turn_reads(id, turn).is_empty());
        if !matches!(turn, "test" | "final") {
            next = continuation.expect("ordinary step advances via Goal without a new user input");
            continue;
        }
        assert!(continuation.is_none());
        let (waiting, goal) = snapshot().await.unwrap();
        let waiting = waiting.unwrap();
        let goal = goal.unwrap();
        if turn == "final" && !final_manual {
            assert_eq!(goal.status, ThreadGoalStatus::Complete);
            assert_eq!(waiting.step, MissionStep::Delivered);
            assert!(!waiting.awaiting_user_verification());
            break;
        }
        assert_eq!(goal.status, ThreadGoalStatus::Paused);
        assert_eq!(goal.goal_id, goal_id);
        let check = if turn == "test" {
            "test-confirm"
        } else {
            "human"
        };
        assert!(control(request(
            waiting.revision,
            "wrong-check",
            MissionAction::ConfirmEvidence,
            Some("not-pending")
        ))
        .await
        .is_err());
        assert!(control(request(
            waiting.revision,
            "resume-without-proof",
            MissionAction::Resume,
            None
        ))
        .await
        .is_err());
        let confirm = request(
            waiting.revision,
            turn,
            MissionAction::ConfirmEvidence,
            Some(check),
        );
        view = control(confirm.clone()).await.unwrap();
        assert_eq!(control(confirm).await.unwrap().revision, view.revision);
        let (stored, goal) = snapshot().await.unwrap();
        let stored = stored.unwrap();
        let goal = goal.unwrap();
        assert_eq!(
            stored
                .evidence
                .iter()
                .filter(|e| e.check_id == check && e.kind == EvidenceKind::UserConfirmation)
                .count(),
            1
        );
        assert_eq!(goal.goal_id, goal_id);
        if turn == "final" {
            assert_eq!(goal.status, ThreadGoalStatus::Complete);
            break;
        }
        assert_eq!(view.current_task_id.as_deref(), Some("docs"));
        assert_eq!(goal.status, ThreadGoalStatus::Paused);
        let old = mission_kickoff_plan(&stored, &goal);
        // Persisted snapshot survives removal of all process-local Goal state.
        coordinator.thread_goal_runtimes.remove(id);
        let runtime_after_restart = coordinator.thread_goal_runtime(id);
        assert!(!coordinator.mission_running(id, Some(&goal)));
        assert!(settle("test", true, None).await.unwrap().is_none());
        assert!(coordinator
            .mission_turn_scope(&session, Some("docs"), None, DialogTriggerSource::DesktopUi)
            .await
            .is_err());
        let resume = request(view.revision, "resume", MissionAction::Resume, None);
        view = control(resume.clone()).await.unwrap();
        assert_eq!(control(resume).await.unwrap().revision, view.revision);
        let (stored, goal) = snapshot().await.unwrap();
        let goal = goal.unwrap();
        assert_eq!(
            goal.auto_continuation_count,
            old.user_message_metadata["autoContinuationAttempt"]
                .as_u64()
                .unwrap() as u32
        );
        assert!(!coordinator
            .thread_goal_continuation_is_current(id, &old.user_message_metadata)
            .await
            .unwrap());
        assert!(settle("test", true, None).await.unwrap().is_none());
        assert!(runtime_after_restart.current_turn_usage().is_some());
        let stored = stored.unwrap();
        assert!(stored.run_generation > run_generation);
        run_generation = stored.run_generation;
        next = mission_kickoff_plan(&stored, &goal);
    }
    assert_eq!(view.step, MissionStep::Delivered);
    assert_eq!((view.accepted_phases, view.accepted_tasks), (2, 3));
    assert_eq!(view.goal_id.as_deref(), Some(goal_id.as_str()));
    assert!(settle("final", true, None).await.unwrap().is_none());
    assert_eq!(snapshot().await.unwrap().0.unwrap().revision, view.revision);
}

#[test]
fn mission_planning_allowlist_cannot_expand_existing_permissions() {
    let mut restrictions = crate::agentic::tools::ToolRuntimeRestrictions::default();
    mission::tools::restrict(&mut restrictions, true);
    assert!(restrictions.allowed_tool_names.contains("Read"));
    for forbidden in ["Write", "Edit", "RunCode", "Task", "Bash", "update_goal"] {
        assert!(!restrictions.allowed_tool_names.contains(forbidden));
    }
    restrictions.allowed_tool_names = ["Write".to_owned()].into_iter().collect();
    mission::tools::restrict(&mut restrictions, true);
    assert!(!restrictions.allowed_tool_names.is_empty());
    assert!(!restrictions.allowed_tool_names.contains("Read"));
    assert!(!restrictions.allowed_tool_names.contains("Write"));
}

#[test]
fn mission_model_revision_accepts_only_exact_safe_integers() {
    for (number, expected) in [
        (json!(1), 1),
        (json!(1.0), 1),
        (json!(0.0), 0),
        (json!(9_007_199_254_740_991_u64), 9_007_199_254_740_991),
        (json!(9_007_199_254_740_991.0), 9_007_199_254_740_991),
    ] {
        let update: ModelUpdate = serde_json::from_value(json!({
            "missionId":"mission", "expectedRevision":number, "action":"submit_task"
        }))
        .unwrap();
        assert_eq!(update.expected_revision, expected);
    }
    for number in [
        json!(-1),
        json!(-1.0),
        json!(1.5),
        json!(1.0000000000000002),
        json!(9_007_199_254_740_992_u64),
        json!(9_007_199_254_740_992.0),
        json!(u64::MAX),
        json!(1e100),
        json!("1"),
        json!(true),
        Value::Null,
    ] {
        let result = serde_json::from_value::<ModelUpdate>(json!({
            "missionId":"mission", "expectedRevision":number, "action":"submit_task"
        }));
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("non-negative safe integer"));
    }
}

#[tokio::test]
#[ignore = "run explicitly with OPENBITFUN_PRODUCT_ID=jbots"]
async fn mission_legacy_planning_failure_and_stale_outcomes_are_recoverable() {
    assert!(mission_supported());
    let (coordinator, manager) = super::super::test_support::test_persistent_coordinator();
    let workspace = tempfile::tempdir().unwrap();
    let (tool_context, source_digest) = review_workspace(workspace.path());
    crate::service::workspace::legacy_compat::register_local_fixture_blocking(workspace.path());
    let session = manager
        .create_session(
            "Mission planning recovery".into(),
            "Standard".into(),
            SessionConfig {
                workspace_path: Some(workspace.path().to_string_lossy().into_owned()),
                enable_tools: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &session.session_id;
    let storage = manager.effective_session_storage_path(id).await.unwrap();
    let mut record = fixture();
    record.session_id = id.clone();
    record.planning_turn_id = new_planning_turn();
    record.step = MissionStep::Planning;
    record.plan = None;
    record.plan_version = 0;
    coordinator
        .save_mission(&storage, &record, None, None)
        .await
        .unwrap();

    let get = || {
        coordinator.get_session_mission(GetMissionRequest {
            session_id: id.clone(),
            phase_id: None,
            task_id: None,
            known_revision: None,
        })
    };
    let prepare = |turn: String, completed| {
        let coordinator = &coordinator;
        async move {
            coordinator
                .prepare_goal_continuation_after_turn(
                    id,
                    &turn,
                    "Plan the Mission",
                    None,
                    completed,
                )
                .await
        }
    };
    let snapshot = || coordinator.mission_snapshot(id, &storage);
    let stale = get().await.unwrap().unwrap();
    assert_eq!(stale.blocker.as_deref(), Some(PLANNING_STOPPED));
    assert!(stale.allowed_actions.contains(&MissionAction::Retry));
    assert!(snapshot().await.unwrap().0.unwrap().blocker.is_none());

    let turn = record.planning_turn_id.clone();
    manager
        .update_session_state(
            id,
            SessionState::Processing {
                current_turn_id: turn.clone(),
                phase: ProcessingPhase::ToolCalling,
            },
        )
        .await
        .unwrap();
    let running = get().await.unwrap().unwrap();
    assert!(running.blocker.is_none());
    assert!(!running.allowed_actions.contains(&MissionAction::Retry));
    manager
        .update_session_state(id, SessionState::Idle)
        .await
        .unwrap();

    assert!(prepare(turn.clone(), true).await.unwrap().is_none());
    assert!(prepare(turn.clone(), false).await.unwrap().is_none());
    let (failed, goal) = snapshot().await.unwrap();
    let mut failed = failed.unwrap();
    assert_eq!(failed.revision, 2);
    assert_eq!(failed.blocker.as_deref(), Some(PLAN_NOT_SUBMITTED));
    assert!(goal.is_none());

    // Persist a new reservation as the retry control does, without running a model.
    failed.planning_turn_id = new_planning_turn();
    failed.blocker = None;
    failed.commit_operation("retry".into());
    coordinator
        .save_mission(&storage, &failed, None, Some((&failed.mission_id, 2)))
        .await
        .unwrap();
    assert!(prepare(turn, true).await.unwrap().is_none());
    assert!(snapshot().await.unwrap().0.unwrap().blocker.is_none());
    assert!(prepare(failed.planning_turn_id.clone(), false)
        .await
        .unwrap()
        .is_none());
    let mut stopped = snapshot().await.unwrap().0.unwrap();
    assert_eq!(stopped.revision, 4);
    assert_eq!(stopped.blocker.as_deref(), Some(PLANNING_STOPPED));

    // A valid draft is not a failure, and duplicate settlement cannot bind a second Goal.
    stopped.mode = MissionMode::Auto;
    stopped.planning_turn_id = new_planning_turn();
    stopped.blocker = None;
    stopped.commit_operation("retry-auto".into());
    let turn = stopped.planning_turn_id.clone();
    coordinator
        .save_mission(&storage, &stopped, None, Some((&stopped.mission_id, 4)))
        .await
        .unwrap();
    manager
        .update_session_state(
            id,
            SessionState::Processing {
                current_turn_id: turn.clone(),
                phase: ProcessingPhase::ToolCalling,
            },
        )
        .await
        .unwrap();
    mission::seed_read_receipt(
        id,
        &turn,
        "read",
        ReadReceipt {
            path: "requirements.md".into(),
            digest: source_digest,
            full: true,
        },
    );
    let update = serde_json::from_value(json!({
        "missionId": stopped.mission_id, "expectedRevision": 5.0,
        "action": "submit_plan", "plan": fixture().plan.unwrap(),
    }))
    .unwrap();
    let draft = coordinator
        .update_mission_from_model(id, &turn, "submit", update, &tool_context)
        .await
        .unwrap();
    assert_eq!(draft.step, MissionStep::AwaitingApproval);
    assert!(draft.goal_id.is_none());
    manager
        .update_session_state(id, SessionState::Idle)
        .await
        .unwrap();
    assert!(prepare(turn.clone(), true).await.unwrap().is_none());
    let (approved, goal) = snapshot().await.unwrap();
    let approved = approved.unwrap();
    let goal = goal.unwrap();
    assert_eq!(approved.step, MissionStep::ExecuteTask);
    assert_eq!(approved.goal_id.as_ref(), Some(&goal.goal_id));
    assert!(prepare(turn, true).await.unwrap().is_none());
    let (after, after_goal) = snapshot().await.unwrap();
    assert_eq!(after.unwrap().revision, approved.revision);
    assert_eq!(after_goal.unwrap(), goal);
}

#[tokio::test]
#[ignore = "run explicitly with OPENBITFUN_PRODUCT_ID=jbots"]
async fn mission_user_draft_preview_requires_explicit_application_or_discard() {
    assert!(mission_supported());
    let (coordinator, manager) = super::super::test_support::test_persistent_coordinator();
    let coordinator = Arc::new(coordinator);
    let scheduler = DialogScheduler::new(coordinator.clone(), manager.clone());
    coordinator.bind_dialog_scheduler(&scheduler);
    let workspace = tempfile::tempdir().unwrap();
    let (tool_context, source_digest) = review_workspace(workspace.path());
    crate::service::workspace::legacy_compat::register_local_fixture_blocking(workspace.path());
    let session = manager
        .create_session(
            "Mission preview".into(),
            "Standard".into(),
            SessionConfig {
                workspace_path: Some(workspace.path().to_string_lossy().into_owned()),
                enable_tools: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &session.session_id;
    let storage = manager.effective_session_storage_path(id).await.unwrap();
    let mut record = fixture();
    record.session_id = id.clone();
    record
        .source_digests
        .insert("requirements.md".into(), source_digest);
    coordinator
        .save_mission(&storage, &record, None, None)
        .await
        .unwrap();
    let original = record.plan.as_ref().unwrap();
    let mut preview = original.clone();
    preview.phases[0].title = "Preview only".into();
    let turn = "ordinary-user-adjustment";
    let source = DialogTriggerSource::DesktopUi;
    assert_eq!(
        coordinator
            .mission_turn_scope(&session, Some(turn), None, source)
            .await
            .unwrap()
            .unwrap()
            .0,
        mission::tools::DRAFT_ADJUSTMENT_SCOPE
    );
    assert!(coordinator
        .mission_turn_scope(
            &session,
            Some(turn),
            None,
            DialogTriggerSource::AgentSession
        )
        .await
        .is_err());
    let peer = json!({(TOOL_CONTEXT_PEER_DEVICE_CONTROL_KEY): true});
    assert!(coordinator
        .mission_turn_scope(&session, Some(turn), Some(&peer), source)
        .await
        .is_err());
    assert!(coordinator
        .mission_turn_scope(&session, Some(&record.planning_turn_id), None, source)
        .await
        .is_err());

    let get = || {
        coordinator.get_session_mission(GetMissionRequest {
            session_id: id.clone(),
            phase_id: None,
            task_id: None,
            known_revision: None,
        })
    };
    let control = |revision, op: &str, action| {
        coordinator.control_session_mission(ControlMissionRequest {
            session_id: id.clone(),
            mission_id: record.mission_id.clone(),
            expected_revision: revision,
            operation_id: op.to_owned(),
            action,
            check_id: None,
            summary: None,
            plan: None,
        })
    };
    let run = || {
        manager.update_session_state(
            id,
            SessionState::Processing {
                current_turn_id: turn.into(),
                phase: ProcessingPhase::ToolCalling,
            },
        )
    };
    let submit = |revision, call, plan| {
        coordinator.update_mission_from_model(
            id,
            turn,
            call,
            ModelUpdate {
                mission_id: record.mission_id.clone(),
                expected_revision: revision,
                action: ModelAction::SubmitPlan { plan },
            },
            &tool_context,
        )
    };
    let receipt = |digest, full| {
        mission::seed_read_receipt(
            id,
            turn,
            "read",
            ReadReceipt {
                path: "requirements.md".into(),
                digest,
                full,
            },
        )
    };
    run().await.unwrap();
    let model = coordinator
        .get_mission_for_model(id, turn, None, None)
        .await
        .unwrap();
    assert_eq!(
        model["draftPlan"]["phases"][0]["title"],
        original.phases[0].title.as_str()
    );
    assert!(coordinator
        .admit_mission_file_tool(id, turn, true)
        .await
        .is_err());
    assert!(submit(1, "missing-read", preview.clone()).await.is_err());
    receipt(source_digest, false);
    assert!(submit(1, "partial-read", preview.clone()).await.is_err());
    receipt([2; 32], true);
    assert!(submit(1, "changed-source", preview.clone()).await.is_err());
    receipt(source_digest, true);
    let proposed = submit(1, "proposal", preview.clone()).await.unwrap();
    assert!(submit(1, "stale-model-revision", preview.clone())
        .await
        .is_err());
    assert_eq!((proposed.revision, proposed.plan_version), (2, 1));
    assert!(proposed.goal_id.is_none());
    assert!(control(2, "busy", MissionAction::DiscardPreview)
        .await
        .is_err());
    manager
        .update_session_state(id, SessionState::Idle)
        .await
        .unwrap();
    assert!(coordinator
        .prepare_goal_continuation_after_turn(id, turn, "Adjust this Mission", None, true)
        .await
        .unwrap()
        .is_none());
    assert!(mission::turn_reads(id, turn).is_empty());
    let pending = serde_json::to_value(get().await.unwrap().unwrap()).unwrap();
    assert_eq!(
        pending["draftPlan"]["phases"][0]["title"],
        original.phases[0].title.as_str()
    );
    assert_eq!(
        pending["draftPreview"]["phases"][0]["title"],
        "Preview only"
    );
    assert_eq!(
        pending["allowedActions"],
        json!(["apply_preview", "discard_preview", "terminate"])
    );
    assert!(control(2, "approve-preview", MissionAction::Approve)
        .await
        .is_err());
    assert!(control(1, "stale-apply", MissionAction::ApplyPreview)
        .await
        .is_err());
    let discarded = control(2, "discard", MissionAction::DiscardPreview)
        .await
        .unwrap();
    assert_eq!((discarded.revision, discarded.plan_version), (3, 1));
    assert_eq!(
        control(2, "discard", MissionAction::DiscardPreview)
            .await
            .unwrap()
            .revision,
        3
    );
    let current = get().await.unwrap().unwrap();
    assert!(current.draft_preview.is_none());
    assert_eq!(
        current.draft_plan.unwrap().phases[0].title,
        original.phases[0].title
    );

    run().await.unwrap();
    receipt(source_digest, true);
    submit(3, "new-proposal", preview).await.unwrap();
    manager
        .update_session_state(id, SessionState::Idle)
        .await
        .unwrap();
    assert!(coordinator
        .prepare_goal_continuation_after_turn(id, turn, "Adjust again", None, true)
        .await
        .unwrap()
        .is_none());
    let applied = control(4, "apply", MissionAction::ApplyPreview)
        .await
        .unwrap();
    assert_eq!((applied.revision, applied.plan_version), (5, 2));
    assert_eq!(
        control(4, "apply", MissionAction::ApplyPreview)
            .await
            .unwrap()
            .revision,
        5
    );
    assert_eq!(applied.step, MissionStep::AwaitingApproval);
    let current = get().await.unwrap().unwrap();
    assert!(current.draft_preview.is_none());
    assert_eq!(current.draft_plan.unwrap().phases[0].title, "Preview only");
    assert!(coordinator
        .mission_snapshot(id, &storage)
        .await
        .unwrap()
        .1
        .is_none());
}

#[test]
fn mission_execution_inherits_the_goal_tool_policy() {
    let mut restrictions = crate::agentic::tools::ToolRuntimeRestrictions::default();
    mission::tools::restrict(&mut restrictions, false);
    assert!(restrictions.allowed_tool_names.is_empty());
    restrictions.allowed_tool_names = ["Read", "AgentSpawn", "ExecCommand"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let before = restrictions.allowed_tool_names.clone();
    mission::tools::restrict(&mut restrictions, false);
    assert_eq!(restrictions.allowed_tool_names, before);
}

#[test]
fn mission_serial_phases_allow_ready_tasks_in_any_order_but_require_final_evidence() {
    let mut record = fixture();
    assert!(record.active_task_ids.is_empty()); // schema v1 before task selection
    let plan = record.plan.as_mut().unwrap();
    for phase in &mut plan.phases {
        phase.checks.clear();
        for task in &mut phase.tasks {
            task.checks.clear();
        }
    }
    plan.phases[1].tasks[1].depends_on = vec!["config".into()];
    plan.final_checks.truncate(1);
    plan.validate(&record.sources).unwrap();
    let goal = approve(&mut record, None).unwrap();
    assert!(record.start_tasks(vec!["docs".into()]).is_err());
    submit_current_for_acceptance(&mut record).unwrap();
    assert!(record.accepted_phases.contains("first"));
    assert!(record
        .start_tasks(vec!["test".into(), "test".into()])
        .is_err());
    let update: ModelUpdate = serde_json::from_value(json!({
        "missionId":"mission", "expectedRevision":1, "action":"start_tasks", "taskIds":["docs","test"]
    })).unwrap();
    let ModelAction::StartTasks { task_ids } = update.action else {
        panic!("missing task IDs")
    };
    record.start_tasks(task_ids).unwrap();
    let view = record.view(Some(&goal), true, None, None).unwrap();
    assert_eq!(view.current_task_id.as_deref(), Some("docs"));
    assert_eq!(view.active_task_ids, ["docs", "test"]);
    assert!(record
        .view(Some(&goal), false, None, None)
        .unwrap()
        .active_task_ids
        .is_empty());
    submit_current_for_acceptance(&mut record).unwrap();
    assert!(record.start_tasks(vec!["docs".into()]).is_err());
    assert_eq!(record.active_task_ids, ["test"]);
    submit_current_for_acceptance(&mut record).unwrap();
    assert_eq!(record.step, MissionStep::ReviewFinal);
    assert!(record.active_task_ids.is_empty());
    assert!(verify_step_reads(&record, "current-turn", &Default::default()).is_err());
    assert!(accept_current(&mut record).is_err());
    verify(&mut record, "final-review", EvidenceKind::ModelReview);
    record.final_review_confirmable = true;
    accept_current(&mut record).unwrap();
    assert_eq!(record.step, MissionStep::Delivered);
}

#[test]
fn mission_selection_does_not_override_legacy_gates_or_task_dependencies() {
    let mut record = fixture();
    approve(&mut record, None).unwrap();
    assert!(accept_current(&mut record).is_err());
    verify(&mut record, "config-review", EvidenceKind::ModelReview);
    accept_current(&mut record).unwrap();
    assert!(record.start_tasks(vec!["test".into()]).is_err());
    verify(&mut record, "first-review", EvidenceKind::ModelReview);
    accept_current(&mut record).unwrap();
    assert!(record
        .start_tasks(vec!["test".into(), "docs".into()])
        .is_err());
    submit_current_for_acceptance(&mut record).unwrap();
    assert!(record.awaiting_user_verification());
    assert!(record.start_tasks(vec!["test".into()]).is_err());
}

#[tokio::test]
async fn mission_rehashes_current_evidence_after_external_edits_and_removal() {
    let workspace = tempfile::tempdir().unwrap();
    let (context, digest) = review_workspace(workspace.path());
    let path = workspace.path().join("requirements.md");
    let mut record = fixture();
    approve(&mut record, None).unwrap();
    verify(&mut record, "config-review", EvidenceKind::ModelReview);
    record.evidence[0].artifact_version = Some(hex::encode(digest));
    let receipts = std::collections::BTreeMap::from([(
        "read-call".to_owned(),
        ReadReceipt {
            path: "requirements.md".into(),
            digest,
            full: true,
        },
    )]);
    let mut reads = receipts.clone();
    refresh_review_receipts(&context, &record, &ModelAction::SubmitTask, &mut reads).await;
    verify_step_reads(&record, "current-turn", &reads).unwrap();
    std::fs::write(&path, b"Requirements").unwrap();
    refresh_review_receipts(&context, &record, &ModelAction::SubmitTask, &mut reads).await;
    assert!(verify_step_reads(&record, "current-turn", &reads).is_err());
    std::fs::remove_file(path).unwrap();
    let mut reads = receipts;
    refresh_review_receipts(&context, &record, &ModelAction::ReviewFinal, &mut reads).await;
    assert!(source_digests(&record, &reads).is_err());
}
