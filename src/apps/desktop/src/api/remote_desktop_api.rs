//! Desktop commands for multi-device Remote Desktop over OpenBitFun Link.
//!
//! - Host side (`remote_desktop_capabilities`, `remote_desktop_open`,
//!   `remote_desktop_control`, `remote_desktop_close`)
//!   enforces the existing `device::remote_control_allowed()` setting ("允许其他设备控制本机").
//! - Controlled-device indicator (`remote_desktop_host_status`, `ControllerLocal`) exposes
//!   active incoming sessions so this machine can show a live indicator banner with one-click
//!   disconnect.
//! - Native Desktop viewer (`remote_desktop_local_viewer_open/close`, `ControllerLocal`)
//!   opens a native RustDesk window or returns a private loopback URL for the Web Viewer.

use std::sync::{Arc, OnceLock};

use openbitfun_link::Link;
use openbitfun_product_domains::fleet::FleetCallRequest;
use openbitfun_product_domains::remote_desktop::{
    RemoteDesktopCapabilities, RemoteDesktopCapabilitiesRequest, RemoteDesktopCloseRequest,
    RemoteDesktopCloseResponse, RemoteDesktopControlRequest, RemoteDesktopControlResponse,
    RemoteDesktopHostStatusResponse, RemoteDesktopLocalSetupRequest, RemoteDesktopLocalSetupStatus,
    RemoteDesktopLocalViewerCloseRequest, RemoteDesktopLocalViewerCloseResponse,
    RemoteDesktopLocalViewerOpenRequest, RemoteDesktopLocalViewerOpenResponse,
    RemoteDesktopOpenRequest, RemoteDesktopOpenResponse, RemoteDesktopSetUnlockRequest,
    RemoteDesktopUnlockStatusResponse, REMOTE_DESKTOP_HOST_INDICATOR_EVENT,
    REMOTE_DESKTOP_VIEWER_CLOSED_EVENT,
};
use openbitfun_remote_desktop::host::{LinkProvider, RemoteDesktopHostManager};
use openbitfun_remote_desktop::viewer::RemoteDesktopViewerManager;
use openbitfun_services_integrations::remote_connect::device;
use serde::Deserialize;
use serde_json::json;

// A viewer may still be waiting for a fleet response when its account is
// retired. Keep the notification even when both transitions occur in one poll.
// A successful renewal of the same account never crosses this boundary.
use tokio::sync::watch;

static RETIRING: std::sync::LazyLock<watch::Sender<usize>> =
    std::sync::LazyLock::new(|| watch::channel(0).0);

struct Retirement<'a>(&'a watch::Sender<usize>);

impl<'a> Retirement<'a> {
    fn begin(scope: &'a watch::Sender<usize>) -> Self {
        scope.send_modify(|n| *n += 1);
        Self(scope)
    }
}

impl Drop for Retirement<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

fn session_current(scope: &watch::Receiver<usize>) -> bool {
    *scope.borrow() == 0 && !scope.has_changed().unwrap_or(true)
}

/// Close both directions and prevent reopening while the caller is replacing
/// credentials. The guard also unblocks a new connection after a failed logout,
/// without restoring any previous viewer or input stream.
pub(crate) async fn retire_account_sessions() -> impl Drop {
    stop_desktop_sessions(device::remote_control_allowed().unwrap_or(false)).await
}

pub(crate) async fn stop_desktop_sessions(allowed: bool) -> impl Drop {
    let retirement = Retirement::begin(&RETIRING);
    if crate::jbots::remote_desktop_enabled() {
        tokio::join!(
            host_manager().close_all(allowed),
            viewer_manager().close_all()
        );
    }
    retirement
}

struct DesktopLinkProvider;

impl LinkProvider for DesktopLinkProvider {
    fn link(&self) -> Option<Arc<Link>> {
        crate::mesh::global().map(|rt| rt.link())
    }
}

fn host_manager() -> &'static Arc<RemoteDesktopHostManager> {
    static MANAGER: OnceLock<Arc<RemoteDesktopHostManager>> = OnceLock::new();
    MANAGER.get_or_init(|| {
        let mgr = Arc::new(RemoteDesktopHostManager::with_permission_check(|| {
            *RETIRING.borrow() == 0 && device::remote_control_allowed().unwrap_or(false)
        }));
        mgr.set_indicator_callback(Arc::new(|status| {
            if let Some(app) = crate::api::remote_connect_api::account_app_handle() {
                if let Err(err) = app.emit(REMOTE_DESKTOP_HOST_INDICATOR_EVENT, status) {
                    log::warn!(
                        "Failed to emit {}: {}",
                        REMOTE_DESKTOP_HOST_INDICATOR_EVENT,
                        err
                    );
                }
            }
        }));
        mgr
    })
}

fn viewer_manager() -> &'static Arc<RemoteDesktopViewerManager> {
    static MANAGER: OnceLock<Arc<RemoteDesktopViewerManager>> = OnceLock::new();
    MANAGER.get_or_init(|| {
        let mgr = Arc::new(RemoteDesktopViewerManager::default());
        mgr.set_exit_callback(Arc::new(|viewer_id, session_id, target_device_id| {
            if let Some(app) = crate::api::remote_connect_api::account_app_handle() {
                let _ = app.emit(
                    REMOTE_DESKTOP_VIEWER_CLOSED_EVENT,
                    json!({
                        "viewerId": viewer_id,
                        "sessionId": session_id,
                    }),
                );
            }
            let scope = RETIRING.subscribe();
            tokio::spawn(async move {
                notify_host_closed(scope, target_device_id, session_id, "viewer_closed").await;
            });
        }));
        mgr
    })
}

/// Turning off incoming control does not end outbound viewing sessions.
pub(super) async fn close_all_host_sessions() {
    if crate::jbots::remote_desktop_enabled() {
        host_manager().close_all(false).await;
    }
}

/// Bind the close request to the original account, even across a sign-out
/// followed by immediate sign-in.
async fn scoped_call<T>(
    mut scope: watch::Receiver<usize>,
    rpc: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if !session_current(&scope) {
        return Err("desktop_account_changed".into());
    }
    tokio::select! {
        biased;
        _ = scope.changed() => Err("desktop_account_changed".into()),
        value = rpc => value,
    }
}

/// Reports RustDesk availability and OS permissions without starting capture.
// @backend-command
pub async fn remote_desktop_capabilities(
    request: RemoteDesktopCapabilitiesRequest,
) -> Result<RemoteDesktopCapabilities, String> {
    let allowed = device::remote_control_allowed().unwrap_or(false);
    Ok(host_manager()
        .inspect(allowed, request.include_displays)
        .await)
}

/// Opens a new incoming Remote Desktop session on this controlled host.
// @backend-command
pub async fn remote_desktop_open(
    request: RemoteDesktopOpenRequest,
) -> Result<RemoteDesktopOpenResponse, String> {
    let allowed = device::remote_control_allowed().unwrap_or(false);
    let local_device_id = crate::mesh::global().and_then(|rt| rt.status().device_id);
    let same_host = local_device_id.is_some()
        && request.controller_device_id.as_deref() == local_device_id.as_deref();
    let provider = DesktopLinkProvider;
    let link_provider: Option<&dyn LinkProvider> = if same_host { None } else { Some(&provider) };
    let res = host_manager()
        .open_session(request, allowed, link_provider)
        .await;
    if let Err(ref err) = res {
        log::warn!("remote_desktop_open failed: {err}");
    }
    res
}

/// Reads session statistics or locks the host and disconnects on explicit request.
// @backend-command
pub async fn remote_desktop_control(
    request: RemoteDesktopControlRequest,
) -> Result<RemoteDesktopControlResponse, String> {
    let allowed = device::remote_control_allowed().unwrap_or(false);
    let provider = DesktopLinkProvider;
    host_manager()
        .control_session(request, allowed, Some(&provider))
        .await
}

/// Closes an active incoming Remote Desktop session.
// @backend-command
pub async fn remote_desktop_close(
    request: RemoteDesktopCloseRequest,
) -> Result<RemoteDesktopCloseResponse, String> {
    let allowed = device::remote_control_allowed().unwrap_or(false);
    Ok(host_manager().close_session(request, allowed).await)
}

/// Returns active incoming sessions controlling THIS device (`ControllerLocal`).
// @backend-command
pub async fn remote_desktop_host_status() -> Result<RemoteDesktopHostStatusResponse, String> {
    let allowed = device::remote_control_allowed().unwrap_or(false);
    Ok(host_manager().host_status(allowed))
}

/// Local-only preflight for the media helper. Peer capability probes never prompt.
// @backend-command
pub async fn remote_desktop_local_setup(
    request: RemoteDesktopLocalSetupRequest,
) -> Result<RemoteDesktopLocalSetupStatus, String> {
    let allowed = device::remote_control_allowed().unwrap_or(false);
    openbitfun_remote_desktop::local_setup(allowed, request.action).await
}

/// Returns the non-sensitive local "Allow remote desktop control" status (`ControllerLocal`).
// @backend-command
pub async fn remote_desktop_unlock_status() -> Result<RemoteDesktopUnlockStatusResponse, String> {
    Ok(host_manager().unlock_manager().status().await)
}

/// Turns local "Allow remote desktop control" on or off (`ControllerLocal`).
/// Enabling access requires local verification. The password is never stored.
/// Turning access off ends open sessions.
// @backend-command
pub async fn remote_desktop_set_unlock(
    request: RemoteDesktopSetUnlockRequest,
) -> Result<RemoteDesktopUnlockStatusResponse, String> {
    host_manager().set_access(request).await
}

/// Opens a RustDesk session with the native client or the host's Web Viewer.
// @backend-command
pub async fn remote_desktop_local_viewer_open(
    request: RemoteDesktopLocalViewerOpenRequest,
) -> Result<RemoteDesktopLocalViewerOpenResponse, String> {
    let scope = RETIRING.subscribe();
    if !session_current(&scope) {
        return Err("desktop_account_changed".into());
    }
    let target_id = request.target_device_id.trim().to_string();
    if target_id.is_empty() {
        return Err("targetDeviceId is required".to_string());
    }

    let config = request.config;
    let link = crate::mesh::global().map(|rt| rt.link());
    let local_device_id = crate::mesh::global().and_then(|rt| rt.status().device_id);
    let same_host = local_device_id.as_deref() == Some(target_id.as_str());
    if link.is_none() && !same_host {
        return Err("link_unavailable".into());
    }
    let controller_name = device::DeviceIdentity::from_current_machine()
        .ok()
        .map(|d| d.device_name)
        .filter(|s| !s.trim().is_empty());

    // When the controller has the native `openbitfun-rd` Flutter client staged, request raw
    // RustDesk server mode (`host_viewer: false`) so desktop connects directly over EasyTier
    // using pure upstream RustDesk end-to-end. Otherwise fall back to the host's web viewer.
    let use_native_rustdesk_client =
        openbitfun_remote_desktop::binaries::find_rustdesk_client().is_some();

    let open_req = RemoteDesktopOpenRequest {
        controller_name,
        controller_device_id: local_device_id,
        host_viewer: !use_native_rustdesk_client,
        config: config.clone(),
    };

    let fleet_resp = crate::fleet::fleet_api::fleet_call_typed(FleetCallRequest {
        target: Some(target_id.clone()),
        command: "remote_desktop_open".to_string(),
        args: json!({ "request": open_req }),
    })
    .await
    .map_err(|err| {
        let msg = err.into_message();
        log::warn!("remote_desktop_local_viewer_open host call failed: {msg}");
        msg
    })?;

    if !session_current(&scope) {
        return Err("desktop_account_changed".into());
    }
    let opened = match RemoteDesktopOpenResponse::deserialize(&fleet_resp) {
        Ok(opened) => opened,
        Err(_) => {
            // The host may already have started the session. Close it without logging
            // the response, which contains a one-time credential.
            if let Some(id) = fleet_resp["sessionId"].as_str().filter(|id| !id.is_empty()) {
                notify_host_closed(scope, target_id, id.to_owned(), "unsupported_protocol").await;
            }
            return Err("unsupported_protocol".into());
        }
    };

    let tunnel_link = if same_host { None } else { link };
    let session_id = opened.session_id.clone();

    let open_result = viewer_manager()
        .open(
            tunnel_link,
            target_id.clone(),
            &request.target_device_name,
            &opened,
            &config,
            request.theme.as_deref(),
            request.locale.as_deref(),
            request.window_title.as_deref(),
        )
        .await;

    if !session_current(&scope) {
        if let Ok(opened_viewer) = open_result {
            viewer_manager().close(&opened_viewer.viewer_id).await;
        }
        return Err("desktop_account_changed".into());
    }
    let opened_viewer = match open_result {
        Ok(v) => v,
        Err(err) => {
            log::warn!("remote_desktop_local_viewer_open viewer launch failed: {err}");
            notify_host_closed(scope, target_id, session_id, "viewer_open_failed").await;
            return Err(err);
        }
    };

    Ok(RemoteDesktopLocalViewerOpenResponse {
        viewer_id: opened_viewer.viewer_id,
        session_id: opened.session_id,
        viewer_url: opened_viewer.viewer_url,
        native_window: opened_viewer.native_window,
        transport_mode: opened.transport_mode,
        route_tier: opened.route_tier,
        codec: opened.codec,
        chroma_444: opened.chroma_444,
        active_display: opened.active_display,
        displays: opened.displays,
        screen_locked: opened.capabilities.screen_locked,
        supports_lock_and_disconnect: opened.capabilities.supports_lock_and_disconnect
            && !config.view_only,
        supports_file_transfer: opened.capabilities.supports_file_transfer && !config.view_only,
    })
}

// Local listeners and clipboard operations must finish before the next dial.
// The peer may already have revoked its route, however. Waiting for a full
// fleet RPC timeout here would also block the next viewer on a different host.
async fn await_close_receipt(
    scope: watch::Receiver<usize>,
    rpc: impl std::future::Future<Output = Result<(), String>>,
) -> Result<(), String> {
    tokio::time::timeout(
        std::time::Duration::from_millis(1250),
        scoped_call(scope, rpc),
    )
    .await
    .map_err(|_| "remote_close_unconfirmed")?
}

async fn notify_host_closed(
    scope: watch::Receiver<usize>,
    target: String,
    session_id: String,
    reason: &'static str,
) {
    let result = await_close_receipt(scope, async move {
        let reply = crate::fleet::fleet_api::fleet_call_typed(FleetCallRequest {
            target: Some(target),
            command: "remote_desktop_close".into(),
            args: json!({ "request": RemoteDesktopCloseRequest {
                session_id,
                reason: Some(reason.into()),
            }}),
        })
        .await
        .map_err(|_| "remote_close_unconfirmed")?;
        // A host that has already removed the session can return closed=false.
        serde_json::from_value::<RemoteDesktopCloseResponse>(reply)
            .map(|_| ())
            .map_err(|_| "invalid_close_receipt".into())
    })
    .await;
    if result.is_err() {
        // Never include RPC data or device identifiers. The local close
        // response only attests to teardown on this controller.
        log::warn!("Remote desktop host cleanup was not confirmed");
    }
}

/// Closes the loopback viewer bridge and its corresponding remote session.
// @backend-command
pub async fn remote_desktop_local_viewer_close(
    request: RemoteDesktopLocalViewerCloseRequest,
) -> Result<RemoteDesktopLocalViewerCloseResponse, String> {
    let scope = RETIRING.subscribe();
    let target = viewer_manager().session_target(&request.viewer_id);
    let closed = viewer_manager().close(&request.viewer_id).await;
    if let Some((session_id, target_device_id)) = target {
        notify_host_closed(scope, target_device_id, session_id, "viewer_closed").await;
    }
    Ok(RemoteDesktopLocalViewerCloseResponse { closed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_lost_close_receipt_does_not_block_the_next_viewer() {
        let scope = watch::channel(0).0;
        let lease = scope.subscribe();
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        let attempt = await_close_receipt(lease.clone(), async move {
            receiver.await.map_err(|_| "closed".into())
        });
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), attempt)
                .await
                .unwrap()
                .unwrap_err(),
            "remote_close_unconfirmed"
        );
        assert!(sender.is_closed());
        assert_eq!(
            await_close_receipt(lease.clone(), async { Ok(()) }).await,
            Ok(())
        );
        drop(Retirement::begin(&scope));
        assert_eq!(
            await_close_receipt(lease, async { panic!("retired close was sent") })
                .await
                .unwrap_err(),
            "desktop_account_changed"
        );
    }

    #[tokio::test]
    async fn sign_out_cancels_pending_rpc_and_rejects_delayed_cleanup() {
        let scope = watch::channel(0).0;
        let lease = scope.subscribe();
        let attempt = scoped_call(lease.clone(), async {
            drop(Retirement::begin(&scope));
            std::future::pending::<Result<(), String>>().await
        });
        let error = tokio::time::timeout(std::time::Duration::from_secs(1), attempt)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error, "desktop_account_changed");
        assert_eq!(
            scoped_call::<()>(lease.clone(), async { panic!("old RPC ran") })
                .await
                .unwrap_err(),
            error
        );
        assert!(scoped_call(scope.subscribe(), async { Ok(()) })
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn a_failed_sign_out_allows_new_opens_but_never_restores_the_old_lease() {
        let scope = watch::channel(0).0;
        let old = scope.subscribe();
        let mut during = None;
        let result: Result<(), &str> = async {
            let _guard = Retirement::begin(&scope);
            tokio::task::yield_now().await;
            during = Some(scope.subscribe());
            Err("identity unavailable")?;
            Ok(())
        }
        .await;
        assert_eq!(result, Err("identity unavailable"));
        assert!(!session_current(&old));
        assert!(!session_current(&during.unwrap()));
        assert!(session_current(&scope.subscribe()));
    }

    #[test]
    fn viewer_open_cannot_cross_retirement_or_overlap_cleanup() {
        let scope = watch::channel(0).0;
        let original = scope.subscribe();
        assert!(session_current(&original));
        let a = Retirement::begin(&scope);
        let queued = scope.subscribe();
        assert!(!session_current(&queued));
        let b = Retirement::begin(&scope);
        drop(a);
        assert!(!session_current(&scope.subscribe()));
        drop(b);
        assert!(!session_current(&original));
        assert!(!session_current(&queued));
        assert!(session_current(&scope.subscribe()));
    }
}
