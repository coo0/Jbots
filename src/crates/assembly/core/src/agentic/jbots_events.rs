//! Bounded notifications only. The persisted task catalog is the source of truth.
use serde_json::Value;
use std::sync::LazyLock;
use tokio::sync::broadcast;

static CHANGES: LazyLock<broadcast::Sender<Value>> = LazyLock::new(|| broadcast::channel(256).0);

pub fn subscribe_jbots_tasks() -> broadcast::Receiver<Value> {
    CHANGES.subscribe()
}

pub(crate) fn publish_jbots_task(task: Value) {
    // It is normal to have no listeners before the app shell is ready.
    let _ = CHANGES.send(task);
}
