use super::*;
use crate::agentic::coordination::coordinator::test_support::test_coordinator;
use crate::agentic::core::{ProcessingPhase, SessionConfig};
use crate::agentic::session_policy::{parse_session_command, session_commands};
use futures::FutureExt;

#[test]
fn handoff_parsing_and_catalog_follow_the_product() {
    let is_jbots = openbitfun_core_types::product_identity::product_id() == "jbots";
    let focus = "重点继续 Android 锁屏重连，其他事项暂缓\n保留  API 兼容";
    let command = SessionCommandId::Handoff;
    assert_eq!(
        SessionCommandId::parse(" /HANDOFF "),
        is_jbots.then_some(command)
    );
    assert_eq!(
        parse_session_command("/handoff   "),
        is_jbots.then_some((command, None))
    );
    assert_eq!(
        parse_session_command(&format!(" /HaNdOfF\t {focus}  ")),
        is_jbots.then(|| (command, Some(focus.to_owned())))
    );
    assert_eq!(parse_session_command("/handoff-extra 重点"), None);
    assert_eq!(parse_session_command("handoff 重点"), None);

    for running in [false, true] {
        let catalog = session_commands(running);
        assert_eq!(catalog.len(), if is_jbots { 5 } else { 4 });
        let row = catalog.iter().find(|row| row.id == command);
        assert_eq!(row.is_some(), is_jbots);
        if let Some(row) = row {
            assert_eq!(row.command, "/handoff");
            assert_eq!(row.arg_hint.as_deref(), Some("[focus]"));
            assert!(row.idle_only);
            assert_eq!(row.available, !running);
            assert_eq!(serde_json::to_value(row).unwrap()["id"], "handoff");
        }
    }
}

#[tokio::test]
async fn handoff_rechecks_busy_after_waiting_for_the_session_operation_lock() {
    let (coordinator, sessions) = test_coordinator();
    let scheduler = DialogScheduler::new(Arc::new(coordinator), sessions.clone());
    let session_id = "handoff-operation-lock";
    let command = SessionCommandId::Handoff;

    if openbitfun_core_types::product_identity::product_id() != "jbots" {
        let error = scheduler
            .execute_session_command(session_id, command, None, DialogTriggerSource::DesktopUi)
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("unknown_session_command: handoff"));
        return;
    }

    let root = tempfile::tempdir().unwrap();
    crate::service::workspace::legacy_compat::register_local_fixture(root.path(), None).await;
    sessions
        .create_session_with_id(
            Some(session_id.to_owned()),
            "Handoff test".into(),
            "Standard".into(),
            SessionConfig {
                workspace_path: Some(root.path().to_string_lossy().into_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!scheduler.is_session_busy_or_queued(session_id));

    let operation = scheduler.lock_session_operation(session_id).await;
    let request = scheduler.execute_session_command(
        session_id,
        command,
        Some("重点验证 API"),
        DialogTriggerSource::DesktopUi,
    );
    tokio::pin!(request);
    assert!(request.as_mut().now_or_never().is_none());
    sessions
        .update_session_state(
            session_id,
            SessionState::Processing {
                current_turn_id: "admitted-turn".into(),
                phase: ProcessingPhase::Thinking,
            },
        )
        .await
        .unwrap();
    assert!(request.as_mut().now_or_never().is_none());
    drop(operation);

    let error = request.await.unwrap_err().to_string();
    assert!(error.contains(SESSION_COMMAND_BUSY_CODE), "{error}");
    assert!(scheduler.is_session_busy_or_queued(session_id));
}

#[test]
fn handoff_receipt_uses_the_existing_compaction_wire_shape() {
    let receipt = SessionCommandOutcome::CompactionStarted {
        turn_id: "jbots_handoff_test".into(),
    };
    assert_eq!(
        serde_json::to_value(receipt).unwrap(),
        serde_json::json!({ "outcome": "compaction_started", "turnId": "jbots_handoff_test" })
    );
}
