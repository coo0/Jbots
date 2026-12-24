//! Keep management inventory separate from control targets and inbound consent.
use crate::api::account_directory::{with_directory_session, NasScope};
use openbitfun_services_integrations::remote_connect::account::{
    AccountClient, DeviceInfo, DEVICE_KIND_DESKTOP,
};
use openbitfun_services_integrations::remote_connect::device;
use std::collections::HashMap;

pub(crate) async fn managed_devices() -> Result<Vec<DeviceInfo>, String> {
    // A directory 401 only expires the directory token. Use the same
    // account-scoped retry as Fleet rather than clearing the login.
    with_directory_session(|session, url| async move {
        AccountClient::new()
            .list_managed_devices(&url, &session)
            .await
            .map_err(|error| error.to_string())
    })
    .await
}

pub(crate) fn apply_inbound_access(server: &openbitfun_obp::server::ObpServer) {
    if crate::jbots::enabled() {
        server.set_inbound_allowed(device::remote_control_allowed().unwrap_or(false));
    }
}

pub(crate) fn sync_inbound_access() {
    if crate::jbots::enabled() {
        if let Some(server) = crate::backend_protocol::ws::global_server() {
            apply_inbound_access(&server);
        }
    }
}

/// A NAS heartbeat is independent of the legacy relay socket (`online`).
/// The local inbound switch is deliberately not part of outbound policy.
pub(crate) fn nas_control_target(device: &DeviceInfo) -> bool {
    device.device_kind.as_deref() == Some(DEVICE_KIND_DESKTOP)
        && device.directory_online == Some(true)
        && device.remote_control_allowed == Some(true)
        && device.is_compatible()
}

/// Never use the mesh name cache as permission to start a new connection.
pub(crate) async fn nas_targets() -> Result<Option<HashMap<String, String>>, String> {
    let Some(scope) = NasScope::current() else {
        return Ok(None);
    };
    let devices = with_directory_session(|session, url| async move {
        AccountClient::new()
            .list_devices(&url, &session)
            .await
            .map_err(|e| e.to_string())
    })
    .await?;
    if !scope.is_current() || scope.is_retired() {
        return Err("NAS directory changed during target selection".into());
    }
    Ok(Some(
        devices
            .into_iter()
            .filter(nas_control_target)
            .map(|device| {
                let name = device
                    .device_alias
                    .filter(|alias| !alias.trim().is_empty())
                    .unwrap_or(device.device_name);
                (device.device_id, name)
            })
            .collect(),
    ))
}

pub(crate) async fn check_nas_target(device_id: &str) -> Result<(), String> {
    if nas_targets()
        .await?
        .is_some_and(|targets| !targets.contains_key(device_id))
    {
        return Err(format!(
            "mesh_unreachable: {device_id} is not an available remote control target"
        ));
    }
    Ok(())
}
