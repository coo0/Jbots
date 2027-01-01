//! Desktop host adapters. Mesh, Fleet and login internals stay private to their owners.
pub(crate) mod account;
pub(crate) mod devices;
pub(crate) mod updates;

struct TeamEventEmitter(std::sync::Weak<crate::host::NativeHost>);

#[async_trait::async_trait]
impl openbitfun_events::EventEmitter for TeamEventEmitter {
    async fn emit(&self, event: &str, payload: serde_json::Value) -> anyhow::Result<()> {
        if let Some(host) = self.0.upgrade() {
            host.emit(event, payload)?;
        }
        Ok(())
    }
}

pub(crate) fn mount_team(host: &crate::host::HostHandle, data_dir: &std::path::Path) {
    use openbitfun_core::agentic::{
        coordination::{ConversationCoordinator, DialogScheduler},
        jbots_team::mount_local_team,
    };
    use std::sync::Arc;

    if openbitfun_core_types::product_identity::product_id() != "jbots" {
        return;
    }
    let coordinator = host.state::<Arc<ConversationCoordinator>>();
    let scheduler = host.state::<Arc<DialogScheduler>>();
    let emitter = Arc::new(TeamEventEmitter(Arc::downgrade(host.native())));
    match mount_local_team(
        coordinator.inner().clone(),
        scheduler.inner().clone(),
        data_dir,
        emitter,
    ) {
        Ok(team) => {
            host.native().manage(team);
        }
        Err(error) => log::warn!("JBots Team runtime unavailable: {error}"),
    }
}

pub(crate) fn start_session_event_forwarding(host: &crate::host::HostHandle) {
    use openbitfun_core::agentic::mission_mode::{subscribe_mission_updates, MISSION_UPDATED_EVENT};
    use tokio::sync::broadcast::error::RecvError;

    if openbitfun_services_core::product_identity::product_id() != "jbots" {
        return;
    }
    let mut updates = subscribe_mission_updates();
    let host = std::sync::Arc::downgrade(host.native());
    tokio::spawn(async move {
        loop {
            let update = updates.recv().await;
            let Some(host) = host.upgrade() else { break };
            let result = match update {
                Ok(update) => host.emit(MISSION_UPDATED_EVENT, update),
                Err(RecvError::Lagged(skipped)) => host.emit(
                    openbitfun_obp::EVENTS_DROPPED_EVENT,
                    serde_json::json!({ "source": MISSION_UPDATED_EVENT, "skipped": skipped }),
                ),
                Err(RecvError::Closed) => break,
            };
            if let Err(error) = result {
                log::warn!("JBots session event publication failed: {error}");
            }
        }
    });
}

pub(crate) fn enabled() -> bool {
    option_env!("JBOTS_SERVICES") == Some("1")
}

/// Screen control is separate from JBots' existing OBP account control.
pub(crate) fn remote_desktop_enabled() -> bool {
    !enabled() && openbitfun_services_core::product_identity::product_id() != "jbots"
}

pub(crate) fn command_disabled(command: &str) -> bool {
    command.starts_with("remote_desktop_") && !remote_desktop_enabled()
}
