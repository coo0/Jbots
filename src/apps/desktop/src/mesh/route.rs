//! The desktop's [`AccountDeviceMeshRoute`]: Detached Dispatch and IM bots
//! reach new account devices over OBP on the device mesh.
//!
//! A device is routed here when it is in the account mesh and its OBP mesh
//! listener advertises the capability the caller needs (`dispatch_target_v1`,
//! `remote_command_v1`); anything else answers `None` and the caller keeps
//! the legacy relay RPC for that (older) device. One connection per device is
//! kept and reused. It never reads the device's event stream: the connection
//! asks for the smallest event window and never acknowledges, so the target
//! stops sending events after it (calls are not windowed).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use openbitfun_services_integrations::remote_connect::mesh_route::AccountDeviceMeshRoute;
use serde_json::Value;
use tokio::sync::{watch, Mutex};

use super::MeshRuntime;
use crate::backend_protocol::ws::mesh_client::{MeshConnectOptions, MeshObpConnection};

/// Smallest event window the server accepts; the route only makes calls.
const CALL_ONLY_CREDIT_BYTES: u64 = 64 * 1024;

type Connection = Arc<Mutex<Option<Arc<MeshObpConnection>>>>;

#[derive(Default)]
struct Slot {
    connection: Connection,
    // Only the map owns the sender. Removing the slot cancels dials and calls.
    lifetime: watch::Sender<()>,
}

static GLOBAL_ROUTE: OnceLock<Arc<DesktopMeshRoute>> = OnceLock::new();

#[derive(Default)]
pub struct DesktopMeshRoute {
    connections: std::sync::Mutex<HashMap<String, Slot>>,
}

impl DesktopMeshRoute {
    /// Returns the process-wide route instance so sign-out and mesh teardown
    /// can drop all cached peer OBP connections.
    pub fn global() -> Arc<Self> {
        Arc::clone(GLOBAL_ROUTE.get_or_init(|| Arc::new(Self::default())))
    }

    pub fn clear(&self) {
        self.connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    pub(crate) fn disconnect(&self, device_id: &str) {
        self.connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(device_id);
    }

    fn slot(&self, device_id: &str) -> (Connection, watch::Receiver<()>) {
        let mut connections = self.connections.lock().unwrap_or_else(|p| p.into_inner());
        let slot = connections.entry(device_id.to_owned()).or_default();
        (slot.connection.clone(), slot.lifetime.subscribe())
    }

    async fn connection(
        slot: &Connection,
        runtime: &MeshRuntime,
        device_id: &str,
        fresh: bool,
    ) -> Result<Arc<MeshObpConnection>, String> {
        let mut guard = slot.lock().await;
        if let Some(connection) = guard.as_ref() {
            if !fresh && !connection.caller().is_closed() && connection.closed().is_none() {
                return Ok(Arc::clone(connection));
            }
            guard.take();
        }
        let connection = Arc::new(
            runtime
                .connect_device(
                    device_id,
                    MeshConnectOptions {
                        credit_bytes: Some(CALL_ONLY_CREDIT_BYTES),
                        ..MeshConnectOptions::default()
                    },
                )
                .await?,
        );
        *guard = Some(Arc::clone(&connection));
        Ok(connection)
    }

    async fn call_device(
        &self,
        runtime: &MeshRuntime,
        device_id: &str,
        command: &str,
        args: Value,
    ) -> Result<Value, String> {
        let (slot, mut lifetime) = self.slot(device_id);
        tokio::select! {
            biased;
            _ = lifetime.changed() => Err("Mesh device authorization changed".into()),
            result = Self::call_on_slot(&slot, runtime, device_id, command, args) => result,
        }
    }

    async fn call_on_slot(
        slot: &Connection,
        runtime: &MeshRuntime,
        device_id: &str,
        command: &str,
        args: Value,
    ) -> Result<Value, String> {
        let connection = Self::connection(slot, runtime, device_id, false).await?;
        // A transport failure after dispatch is not proof of non-execution.
        // Reconnect on the next request, never replay a JBots mutation.
        if option_env!("JBOTS_SERVICES") == Some("1") {
            return connection
                .call(command, args)
                .await
                .map_err(|error| error.message);
        }
        match connection.call(command, args.clone()).await {
            Err(error) if error.code == 0 => {
                log::info!(
                    "Mesh route reconnecting: device={}, command={}, error={}",
                    device_id,
                    command,
                    error
                );
                let connection = Self::connection(slot, runtime, device_id, true).await?;
                connection
                    .call(command, args)
                    .await
                    .map_err(|error| error.message)
            }
            other => other.map_err(|error| error.message),
        }
    }
}

#[async_trait]
impl AccountDeviceMeshRoute for DesktopMeshRoute {
    async fn call(
        &self,
        device_id: &str,
        required_capability: &str,
        command: &str,
        args: Value,
    ) -> Option<Result<Value, String>> {
        let runtime = super::global()?;
        let capabilities = match runtime.device_capabilities(device_id).await? {
            Ok(capabilities) => capabilities,
            Err(error) => {
                log::warn!(
                    "Mesh device did not answer; not using the relay for it: device={}, command={}, error={}",
                    device_id,
                    command,
                    error
                );
                return Some(Err(error));
            }
        };
        if !capabilities
            .iter()
            .any(|capability| capability == required_capability)
        {
            log::debug!(
                "Mesh device lacks required capability {}: device={}",
                required_capability,
                device_id
            );
            return None;
        }
        Some(self.call_device(&runtime, device_id, command, args).await)
    }

    async fn online_device_ids(&self) -> Vec<String> {
        let Some(runtime) = super::global() else {
            return Vec::new();
        };
        runtime.online_peer_ids().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocation_cancels_only_the_removed_route() {
        let route = DesktopMeshRoute::default();
        let (old, a) = route.slot("a");
        let (_, b) = route.slot("b");
        route.disconnect("a");
        assert!(a.has_changed().is_err());
        assert_eq!(b.has_changed().ok(), Some(false));
        let (new, next) = route.slot("a");
        assert!(!Arc::ptr_eq(&old, &new));
        route.clear();
        assert!(b.has_changed().is_err() && next.has_changed().is_err());
    }
}
