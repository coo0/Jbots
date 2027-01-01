use super::super::SessionManager;
use super::support::{test_manager, TestWorkspace};
use crate::agentic::core::{Message, MessageContent, Session, SessionConfig, SessionState};
use crate::agentic::persistence::{PersistenceManager, SessionRecords};
use crate::agentic::session::compression::handoff;
use crate::service::session::{DialogTurnData, TurnStatus};
use crate::util::errors::{OpenBitFunError, OpenBitFunResult};
use serde_json::json;
use std::{path::Path, sync::Arc};

async fn create_session(manager: &SessionManager, root: &Path) -> Session {
    manager
        .create_session(
            "Handoff recovery".into(),
            "Standard".into(),
            SessionConfig {
                workspace_path: Some(root.to_string_lossy().into_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
}

async fn start_handoff(manager: &SessionManager, id: &str, index: usize) -> String {
    manager
        .start_maintenance_turn(
            id,
            "/handoff".into(),
            Some(format!("jbots_handoff_{index}")),
            Some(json!({"kind": "manual_compaction", "command": "/handoff"})),
        )
        .await
        .unwrap()
}

fn assert_divider(turn: &DialogTurnData, summary: &str) {
    assert_eq!(turn.status, TurnStatus::Completed);
    assert!(turn.error.is_none());
    let [round] = turn.model_rounds.as_slice() else {
        panic!("expected exactly one handoff round");
    };
    let [tool] = round.tool_items.as_slice() else {
        panic!("expected exactly one divider tool result");
    };
    assert_eq!(tool.tool_name, "ContextCompression");
    assert_eq!(tool.status.as_deref(), Some("completed"));
    let result = tool.tool_result.as_ref().unwrap();
    assert!(result.success);
    assert_eq!(result.result["applied"].as_bool(), Some(true));
    assert_eq!(result.result["handoffSummary"].as_str(), Some(summary));
}

#[tokio::test]
async fn ten_committed_handoffs_without_settlement_recover_once_each() {
    let workspace = TestWorkspace::new();
    let root = workspace.path();
    let persistence = Arc::new(PersistenceManager::new(workspace.path_manager()).unwrap());
    let mut manager = test_manager(persistence.clone());
    let session = create_session(&manager, root).await;
    let id = &session.session_id;

    for generation in 1..=10 {
        manager
            .append_voice_exchange(
                id,
                &format!("original-{generation}"),
                format!("old-only-{generation}"),
                "response".into(),
            )
            .await
            .unwrap();
        let turn_id = start_handoff(&manager, id, generation).await;
        let source = manager.get_context_messages(id).await.unwrap();
        let summary = format!("verified facts for segment {generation}");
        let seed = handoff::summary_result(&summary).unwrap().messages;
        let old_scope = manager.get_session(id).unwrap().model_conversation_scope;
        manager
            .commit_handoff_context(id, &turn_id, &source, &seed)
            .await
            .unwrap();
        assert_ne!(
            manager.get_session(id).unwrap().model_conversation_scope,
            old_scope
        );
        // Drop the runtime after the commit write, before complete_maintenance_turn.
        manager.evict_loaded_session_for_test(id);
        drop(manager);
        manager = test_manager(persistence.clone());
        let (_, view) = manager.restore_session_view(root, id).await.unwrap();
        assert_eq!(view.len(), generation * 2);
        assert_divider(view.last().unwrap(), &summary);
        assert!(manager.get_session(id).is_none());
        assert_eq!(
            persistence
                .load_dialog_turn(root, id, generation * 2 - 1)
                .await
                .unwrap()
                .unwrap()
                .status,
            TurnStatus::InProgress,
        );
        let restored = manager.restore_session(root, id).await.unwrap();
        assert_eq!(restored.session_id, *id);
        assert!(matches!(restored.state, SessionState::Idle));
        let context = manager.get_context_messages(id).await.unwrap();
        assert_eq!(context.len(), 1);
        assert_eq!(context[0].id, seed[0].id);
        assert_eq!(
            context[0].metadata.turn_id.as_deref(),
            Some(turn_id.as_str())
        );
        let settled = persistence
            .load_dialog_turn(root, id, generation * 2 - 1)
            .await
            .unwrap()
            .unwrap();
        assert_divider(&settled, &summary);
    }

    manager.evict_loaded_session_for_test(id);
    drop(manager);
    let manager = test_manager(persistence);
    let (restored, turns) = manager.restore_session_with_turns(root, id).await.unwrap();
    let entries = manager.list_sessions(root).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id, *id);
    assert_eq!(restored.dialog_turn_ids.len(), 20);
    assert_eq!(turns.len(), 20);
    for (i, pair) in turns.chunks_exact(2).enumerate() {
        let generation = i + 1;
        assert_eq!(pair[0].turn_id, format!("original-{generation}"));
        assert_eq!(
            pair[0].user_message.content,
            format!("old-only-{generation}")
        );
        assert_eq!(pair[1].turn_id, format!("jbots_handoff_{generation}"));
        assert_divider(
            &pair[1],
            &format!("verified facts for segment {generation}"),
        );
    }
}

#[tokio::test]
async fn interrupted_handoff_without_commit_keeps_previous_segment() {
    for legacy_snapshot in [false, true] {
        let workspace = TestWorkspace::new();
        let root = workspace.path();
        let persistence = Arc::new(PersistenceManager::new(workspace.path_manager()).unwrap());
        let manager = test_manager(persistence.clone());
        let session = create_session(&manager, root).await;
        let id = &session.session_id;
        manager
            .append_voice_exchange(id, "original".into(), "keep me".into(), "response".into())
            .await
            .unwrap();
        start_handoff(&manager, id, 1).await;
        if legacy_snapshot {
            let unmarked = handoff::summary_result("unconfirmed handoff")
                .unwrap()
                .messages;
            persistence
                .save_turn_context_snapshot(root, id, 1, &unmarked)
                .await
                .unwrap();
        }
        manager.evict_loaded_session_for_test(id);
        drop(manager);
        let manager = test_manager(persistence);
        let (_, turns) = manager.restore_session_with_turns(root, id).await.unwrap();
        assert_eq!(turns[1].status, TurnStatus::Error);
        assert!(turns[1]
            .error
            .as_deref()
            .unwrap()
            .contains("without a committed context snapshot"));
        let messages = manager.get_context_messages(id).await.unwrap();
        assert!(matches!(&messages[0].content, MessageContent::Text(text) if text == "keep me"));
        assert!(handoff::committed_summary(&messages, &turns[1].turn_id).is_none());
    }
}

#[tokio::test]
async fn completed_handoff_falls_back_without_replaying_pre_handoff_context() {
    let workspace = TestWorkspace::new();
    let root = workspace.path();
    let persistence = Arc::new(PersistenceManager::new(workspace.path_manager()).unwrap());
    let manager = test_manager(persistence.clone());
    let session = create_session(&manager, root).await;
    let id = &session.session_id;
    manager
        .append_voice_exchange(id, "original".into(), "old-only".into(), "response".into())
        .await
        .unwrap();
    let turn_id = start_handoff(&manager, id, 1).await;
    let seed = handoff::summary_result("durable summary").unwrap().messages;
    let mut turn = persistence
        .load_dialog_turn(root, id, 1)
        .await
        .unwrap()
        .unwrap();
    handoff::recover_turn(&mut turn, &seed[0]).unwrap();
    persistence.save_dialog_turn(root, &turn).await.unwrap();
    let turns = persistence.load_session_turns(root, id).await.unwrap();
    for snapshot in [
        None,
        Some((0, vec![Message::user("older snapshot".into())])),
        Some((1, vec![Message::user("same-index stale snapshot".into())])),
    ] {
        let messages = SessionManager::restore_segment(&turns, snapshot).unwrap();
        assert_eq!(messages.len(), 1);
        assert!(
            matches!(&messages[0].content, MessageContent::Text(text) if text.contains("durable summary"))
        );
    }
    assert_eq!(turn.turn_id, turn_id);
}

struct RejectCompletedTurn(Arc<PersistenceManager>);

#[async_trait::async_trait]
impl SessionRecords for RejectCompletedTurn {
    async fn save_session(&self, path: &Path, session: &Session) -> OpenBitFunResult<()> {
        self.0.save_session(path, session).await
    }

    async fn load_session_with_turns(
        &self,
        path: &Path,
        id: &str,
    ) -> OpenBitFunResult<(Session, Vec<DialogTurnData>)> {
        self.0.load_session_with_turns(path, id).await
    }

    async fn save_dialog_turn(&self, path: &Path, turn: &DialogTurnData) -> OpenBitFunResult<()> {
        if handoff::is_handoff_turn(turn) && turn.status == TurnStatus::Completed {
            return Err(OpenBitFunError::io(
                "injected handoff settlement write failure",
            ));
        }
        self.0.save_dialog_turn(path, turn).await
    }

    async fn load_dialog_turn(
        &self,
        path: &Path,
        id: &str,
        index: usize,
    ) -> OpenBitFunResult<Option<DialogTurnData>> {
        self.0.load_dialog_turn(path, id, index).await
    }
}

#[tokio::test]
async fn failed_handoff_settlement_and_repair_are_retryable_without_publishing_runtime() {
    let workspace = TestWorkspace::new();
    let root = workspace.path();
    let persistence = Arc::new(PersistenceManager::new(workspace.path_manager()).unwrap());
    let mut manager = test_manager(persistence.clone());
    manager.records = Arc::new(RejectCompletedTurn(persistence.clone()));
    let session = create_session(&manager, root).await;
    let id = &session.session_id;
    let turn_id = start_handoff(&manager, id, 1).await;
    let seed = handoff::summary_result("committed despite write failure")
        .unwrap()
        .messages;
    manager
        .commit_handoff_context(id, &turn_id, &[], &seed)
        .await
        .unwrap();
    let mut turn = persistence
        .load_dialog_turn(root, id, 0)
        .await
        .unwrap()
        .unwrap();
    handoff::recover_turn(&mut turn, &seed[0]).unwrap();
    let error = manager
        .complete_maintenance_turn(id, &turn_id, turn.model_rounds, 1)
        .await
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("injected handoff settlement write failure"));
    manager.evict_loaded_session_for_test(id);
    drop(manager);

    let mut manager = test_manager(persistence.clone());
    manager.records = Arc::new(RejectCompletedTurn(persistence.clone()));
    let error = manager.restore_session(root, id).await.unwrap_err();
    assert!(error
        .to_string()
        .contains("Could not persist handoff recovery"));
    assert!(manager.get_session(id).is_none());
    assert!(manager.get_context_messages(id).await.unwrap().is_empty());
    manager.evict_loaded_session_for_test(id);
    drop(manager);

    let manager = test_manager(persistence);
    let (_, turns) = manager.restore_session_with_turns(root, id).await.unwrap();
    assert_divider(&turns[0], "committed despite write failure");
    assert_eq!(
        manager.get_context_messages(id).await.unwrap()[0].id,
        seed[0].id
    );
}
