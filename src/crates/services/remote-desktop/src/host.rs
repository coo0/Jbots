//! Controlled-host session lifecycle supervising the standalone `openbitfun-rustdesk`
//! sidecar over stdin/stdout JSON and OpenBitFun Link tunnels for native KCP/UDP and Web Viewer TCP.
//!
//! Security & privacy invariants:
//! - Enforces `remote_control_allowed` and the local "Allow remote desktop control" switch
//!   (`RemoteUnlockManager`) on every `open_session`, `control_session`, and lock
//!   attempt. Withdrawing either one ends open sessions, also from another process.
//! - Never unlocks a locked host. An interactive session shows the lock screen, where the
//!   controller types the password. A view-only session is refused there.
//! - Never spawns public RustDesk rendezvous/relay traffic; all media, clipboard, input,
//!   and file-transfer traffic rides over OpenBitFun Link's encrypted P2P tunnel.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openbitfun_link::Link;
use openbitfun_product_domains::remote_desktop::{
    RemoteDesktopCapabilities, RemoteDesktopCloseRequest, RemoteDesktopCloseResponse,
    RemoteDesktopCodec, RemoteDesktopControlAction, RemoteDesktopControlRequest,
    RemoteDesktopControlResponse, RemoteDesktopDisplayInfo, RemoteDesktopHostSessionInfo,
    RemoteDesktopHostStatusResponse, RemoteDesktopLocalSetupStatus, RemoteDesktopOpenRequest,
    RemoteDesktopOpenResponse, RemoteDesktopRouteTier, RemoteDesktopSetUnlockRequest,
    RemoteDesktopSetupAction, RemoteDesktopStats, RemoteDesktopTransportMode,
    RemoteDesktopUnlockStatusResponse,
};
use openbitfun_services_core::process_manager::create_tokio_command;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::binaries::find_rustdesk_binary;
use crate::host_process::{HostLines, HostProcess};
use crate::ports::{route_tier_from_mesh, STREAM_SLOTS};
use crate::tunnel::{HostViewerTcpTunnel, HostViewerUdpTunnel};
use crate::unlock::{RemoteUnlockManager, ACCESS_DISABLED};

const SIDECAR_PROTOCOL: u8 = 2;
const PROBE_TIMEOUT: Duration = Duration::from_secs(12);
const READY_TIMEOUT: Duration = Duration::from_secs(15);
/// Longer than the service keeps trying to start a host in another session.
const MOVE_TIMEOUT: Duration = Duration::from_secs(40);
/// How soon an open session notices that access was withdrawn elsewhere, for
/// example with the CLI while the desktop app serves the session.
const ACCESS_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// Supplies the active OpenBitFun Link runtime to the host manager.
pub trait LinkProvider: Send + Sync {
    fn link(&self) -> Option<Arc<Link>>;
}

pub type HostIndicatorCallback = Arc<dyn Fn(RemoteDesktopHostStatusResponse) + Send + Sync>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidecarProbe {
    protocol: u8,
    input: bool,
    screen: bool,
    portal: bool,
    hevc: bool,
    #[serde(default)]
    engine: String,
    #[serde(default)]
    codecs: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SidecarHostStart {
    protocol: u8,
    token: String,
    max_width: u32,
    max_height: u32,
    fps: u32,
    bitrate_kbps: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    preferred_codec: Option<String>,
    audio: bool,
    view_only: bool,
    swap_cmd_ctrl: bool,
    host_viewer: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum SidecarEvent {
    #[serde(rename_all = "camelCase")]
    Ready {
        port: u16,
        #[serde(default)]
        rustdesk_port: Option<u16>,
        #[serde(default)]
        rustdesk_udp_port: Option<u16>,
        protocol: u8,
        input: bool,
        hevc: bool,
        #[serde(default)]
        codecs: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    Layout {
        active: u32,
        displays: Vec<SidecarDisplay>,
    },
    #[serde(rename_all = "camelCase")]
    Stats { stats: SidecarTelemetry },
    #[serde(rename_all = "camelCase")]
    Error { code: String },
    /// Windows moved the user to another session. The service starts a host there,
    /// which reports `Ready` again.
    HostMoved,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidecarDisplay {
    id: u32,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    scale: f32,
    primary: bool,
}

impl SidecarDisplay {
    fn into_domain(self) -> RemoteDesktopDisplayInfo {
        RemoteDesktopDisplayInfo {
            id: self.id.to_string(),
            name: format!("Display {}", self.id + 1),
            width: self.width,
            height: self.height,
            scale_factor: self.scale.max(1.0),
            refresh_hz: 60,
            is_primary: self.primary,
            is_virtual: false,
            origin_x: self.x,
            origin_y: self.y,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SidecarTelemetry {
    fps: f32,
    bitrate_kbps: u32,
    target_kbps: u32,
    rtt_ms: u32,
    width: u32,
    height: u32,
    encode_ms: f32,
    decode_ms: f32,
    frames_encoded: u64,
    frames_presented: u64,
    frames_dropped: u64,
    codec: String,
    hardware_encoder: bool,
    audio: bool,
}

enum HostTunnel {
    Tcp(HostViewerTcpTunnel),
    Udp(HostViewerUdpTunnel),
}

impl HostTunnel {
    async fn shutdown(self) {
        match self {
            Self::Tcp(t) => t.shutdown().await,
            Self::Udp(u) => u.shutdown().await,
        }
    }

    fn link(&self) -> TunnelLink {
        match self {
            Self::Tcp(t) => TunnelLink {
                web: true,
                target: t.target(),
                viewer_closed: Box::pin(t.closed()),
            },
            Self::Udp(u) => TunnelLink {
                web: false,
                target: u.target(),
                viewer_closed: Box::pin(std::future::pending()),
            },
        }
    }
}

/// What the task that watches a session needs of its tunnel.
struct TunnelLink {
    web: bool,
    target: watch::Sender<u16>,
    /// Resolves when a Web Viewer's last connection has stayed away too long.
    viewer_closed: Pin<Box<dyn Future<Output = ()> + Send>>,
}

impl TunnelLink {
    /// Continues the session with another host. The viewer reconnects by itself,
    /// with the same address and token.
    fn follow(&self, port: u16, udp_port: Option<u16>) -> bool {
        let Some(port) = (if self.web { Some(port) } else { udp_port }) else {
            return false;
        };
        self.target.send_replace(port);
        true
    }
}

struct ActiveHostSession {
    session_id: String,
    virtual_port: u16,
    controller_name: String,
    controller_device_id: Option<String>,
    controller_peer_id: Option<u32>,
    view_only: bool,
    started_at_ms: u64,
    process: HostProcess,
    tunnel: Option<HostTunnel>,
    /// Set by [`Sessions::track`].
    watcher: Option<AbortHandle>,
    telemetry: Arc<RwLock<SidecarTelemetry>>,
    displays: Arc<RwLock<(u32, Vec<RemoteDesktopDisplayInfo>)>>,
}

impl ActiveHostSession {
    async fn shutdown(self) {
        if let Some(tunnel) = self.tunnel {
            tunnel.shutdown().await;
        }
        self.process.shutdown().await;
        if let Some(watcher) = self.watcher {
            watcher.abort();
        }
    }
}

/// Session table shared with the tasks that watch individual sessions.
#[derive(Default)]
struct Sessions {
    active: Mutex<HashMap<String, ActiveHostSession>>,
    status_cache: StdMutex<Vec<RemoteDesktopHostSessionInfo>>,
    indicator: StdMutex<Option<HostIndicatorCallback>>,
    /// Shared by every closing session, from its removal until its host ended.
    closing: tokio::sync::RwLock<()>,
}

impl Sessions {
    fn emit_indicator(&self, remote_control_allowed: bool) {
        let status = self.status(remote_control_allowed);
        let cb = self.indicator.lock().ok().and_then(|g| g.clone());
        if let Some(cb) = cb {
            cb(status);
        }
    }

    fn update_status(&self, sessions: &HashMap<String, ActiveHostSession>) {
        let mut list: Vec<RemoteDesktopHostSessionInfo> = sessions
            .values()
            .map(|s| {
                let display_name = s
                    .displays
                    .read()
                    .ok()
                    .and_then(|guard| {
                        let (active, list) = &*guard;
                        list.get(*active as usize)
                            .or_else(|| list.first())
                            .map(|d| d.name.clone())
                    })
                    .unwrap_or_else(|| "Display 1".to_string());
                RemoteDesktopHostSessionInfo {
                    session_id: s.session_id.clone(),
                    view_only: s.view_only,
                    controller_name: s.controller_name.clone(),
                    controller_device_id: s.controller_device_id.clone(),
                    started_at_ms: s.started_at_ms,
                    display_name,
                    transport_mode: RemoteDesktopTransportMode::RustdeskLink,
                    route_tier: RemoteDesktopRouteTier::Unknown,
                    privacy_screen_active: false,
                }
            })
            .collect();
        list.sort_by_key(|s| s.started_at_ms);
        if let Ok(mut cache) = self.status_cache.lock() {
            *cache = list;
        }
    }

    fn status(&self, remote_control_allowed: bool) -> RemoteDesktopHostStatusResponse {
        let active_sessions = self
            .status_cache
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        RemoteDesktopHostStatusResponse {
            active_sessions,
            remote_control_allowed,
        }
    }

    async fn close(&self, session_id: &str, remote_control_allowed: bool) -> bool {
        let _closing = self.closing.read().await;
        let session = {
            let mut guard = self.active.lock().await;
            let session = guard.remove(session_id);
            self.update_status(&guard);
            session
        };
        let Some(session) = session else {
            return false;
        };
        self.emit_indicator(remote_control_allowed);
        session.shutdown().await;
        true
    }

    /// Lists a session and starts the task that ends it on its own.
    async fn track(
        self: &Arc<Self>,
        mut session: ActiveHostSession,
        lines: HostLines,
        permitted: impl Fn() -> bool + Send + Sync + 'static,
    ) {
        // The watcher closes the session through this table. Holding the lock
        // until it is listed keeps a host that dies at once from being missed.
        let mut guard = self.active.lock().await;
        let id = session.session_id.clone();
        let watcher = tokio::spawn(watch_session(
            Arc::clone(self),
            id.clone(),
            lines,
            session.tunnel.as_ref().map(HostTunnel::link),
            Arc::clone(&session.telemetry),
            Arc::clone(&session.displays),
            permitted,
        ));
        session.watcher = Some(watcher.abort_handle());
        guard.insert(id, session);
        self.update_status(&guard);
    }

    // A force-quit phone leaves TCP established until Link's timeout. A new
    // controller node cannot own those old sockets. With no unambiguous node
    // change, only replace a viewer that already lost its last stream.
    async fn retire_abandoned(&self, controller: &str, peer_id: Option<u32>, allowed: bool) {
        let _closing = self.closing.read().await;
        let removed = {
            let mut guard = self.active.lock().await;
            let removed: Vec<_> = guard
                .extract_if(|_, session| {
                    if session.controller_device_id.as_deref() != Some(controller) {
                        return false;
                    }
                    let Some(HostTunnel::Tcp(tunnel)) = &session.tunnel else {
                        return false;
                    };
                    let restarted = session
                        .controller_peer_id
                        .zip(peer_id)
                        .is_some_and(|(old, new)| old != new);
                    restarted || tunnel.retire_if_detached()
                })
                .map(|(_, session)| session)
                .collect();
            if removed.is_empty() {
                return;
            }
            self.update_status(&guard);
            removed
        };
        self.emit_indicator(allowed);
        log::info!(
            "Reclaiming abandoned remote desktop viewers before reopen: count={}",
            removed.len()
        );
        for session in removed {
            session.shutdown().await;
        }
    }
}

/// Supervises incoming Remote Desktop sessions on the controlled host.
pub struct RemoteDesktopHostManager {
    sessions: Arc<Sessions>,
    unlock: Arc<RemoteUnlockManager>,
    permission_check: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Default for RemoteDesktopHostManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteDesktopHostManager {
    pub fn new() -> Self {
        Self::with_permission_check(|| true)
    }

    pub fn with_permission_check(check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            sessions: Arc::default(),
            unlock: Arc::new(RemoteUnlockManager::new()),
            permission_check: Arc::new(check),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_unlock(
        unlock: Arc<RemoteUnlockManager>,
        check: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            sessions: Arc::default(),
            unlock,
            permission_check: Arc::new(check),
        }
    }

    pub fn set_indicator_callback(&self, cb: HostIndicatorCallback) {
        if let Ok(mut guard) = self.sessions.indicator.lock() {
            *guard = Some(cb);
        }
    }

    pub fn unlock_manager(&self) -> Arc<RemoteUnlockManager> {
        Arc::clone(&self.unlock)
    }

    /// Turns "Allow remote desktop control" on or off for this device. Turning it
    /// off has ended every open session when this returns.
    pub async fn set_access(
        &self,
        request: RemoteDesktopSetUnlockRequest,
    ) -> Result<RemoteDesktopUnlockStatusResponse, String> {
        let result = self.unlock.configure(request).await;
        if !self.unlock.is_enabled() {
            self.close_all((self.permission_check)()).await;
        }
        result
    }

    /// Both switches, evaluated again at every step that could outlast them.
    fn permitted(&self, remote_control_allowed: bool) -> impl Fn() -> bool + Send + Sync + Clone {
        let check = Arc::clone(&self.permission_check);
        let unlock = Arc::clone(&self.unlock);
        move || remote_control_allowed && check() && unlock.is_enabled()
    }

    pub fn host_status(&self, remote_control_allowed: bool) -> RemoteDesktopHostStatusResponse {
        self.sessions.status(remote_control_allowed)
    }

    /// Passive capability inspection. Never triggers OS permission dialogs.
    pub async fn inspect(
        &self,
        remote_control_allowed: bool,
        _include_displays: bool,
    ) -> RemoteDesktopCapabilities {
        self.unlock.refresh().await;
        let screen_locked = self.unlock.is_screen_locked();
        let supports_lock = self.unlock.supports_lock();
        let active_sessions = self.sessions.active.lock().await.len() as u32;

        if let Some(reason) = self.unlock.display_error() {
            return RemoteDesktopCapabilities {
                supported: false,
                remote_control_allowed,
                permissions_granted: false,
                screen_recording_granted: false,
                input_control_granted: false,
                permission_reason: Some(reason.to_string()),
                platform: host_platform().to_string(),
                engine: "rustdesk".to_string(),
                active_sessions,
                screen_locked,
                ..Default::default()
            };
        }

        let probe = run_sidecar_probe(false, false).await;
        match probe {
            Ok(p) => {
                let codecs: Vec<RemoteDesktopCodec> = p
                    .codecs
                    .iter()
                    .filter_map(|c| RemoteDesktopCodec::from_wire(c))
                    .collect();
                let codecs = if codecs.is_empty() {
                    default_codecs(p.hevc)
                } else {
                    codecs
                };
                let perm_reason = if !self.unlock.is_enabled() {
                    Some("remote_desktop_access_disabled".to_string())
                } else if !p.screen && !p.portal {
                    Some("screen_recording_required".to_string())
                } else if !p.input && !p.portal {
                    Some("input_permission_required".to_string())
                } else {
                    None
                };
                RemoteDesktopCapabilities {
                    supported: true,
                    remote_control_allowed,
                    permissions_granted: (p.screen && p.input) || p.portal,
                    screen_recording_granted: p.screen || p.portal,
                    input_control_granted: p.input || p.portal,
                    permission_reason: perm_reason,
                    platform: host_platform().to_string(),
                    codecs,
                    supports_444: false,
                    supports_audio: true,
                    supports_clipboard: true,
                    supports_virtual_display: false,
                    supports_privacy_screen: false,
                    supports_link_udp: true,
                    displays: Vec::new(),
                    active_sessions,
                    engine: if p.engine.is_empty() {
                        "rustdesk".to_string()
                    } else {
                        p.engine
                    },
                    rustdesk_installed: true,
                    supports_host_viewer: true,
                    supports_rustdesk_link: true,
                    supports_file_transfer: true,
                    supports_lock_and_disconnect: supports_lock,
                    screen_locked,
                }
            }
            Err(reason) => RemoteDesktopCapabilities {
                supported: false,
                remote_control_allowed,
                permissions_granted: false,
                screen_recording_granted: false,
                input_control_granted: false,
                permission_reason: Some(reason),
                platform: host_platform().to_string(),
                engine: "rustdesk".to_string(),
                active_sessions,
                screen_locked,
                ..Default::default()
            },
        }
    }

    /// Opens a new RustDesk remote desktop session on this controlled host.
    pub async fn open_session(
        &self,
        request: RemoteDesktopOpenRequest,
        remote_control_allowed: bool,
        link_provider: Option<&dyn LinkProvider>,
    ) -> Result<RemoteDesktopOpenResponse, String> {
        if !remote_control_allowed || !(self.permission_check)() {
            return Err(
                "remote_control_disabled: Allow other devices to control this device is turned off"
                    .to_string(),
            );
        }

        // The local switch covers viewing as well. A locked host stays locked: the
        // controller sees the lock screen and types the password there.
        let permitted = self.permitted(remote_control_allowed);
        self.unlock.preflight(request.config.view_only).await?;
        #[cfg(target_os = "macos")]
        crate::unlock::macos::wake_display();

        let link = link_provider.and_then(|p| p.link());
        let mut controller_peer_id = None;
        if request.host_viewer {
            if let (Some(link), Some(controller)) = (
                link.as_ref(),
                request
                    .controller_device_id
                    .as_deref()
                    .filter(|id| !id.trim().is_empty()),
            ) {
                if let Some(node) = link.node() {
                    controller_peer_id = node.controller_peer_id(controller).await;
                }
                self.sessions
                    .retire_abandoned(controller, controller_peer_id, remote_control_allowed)
                    .await;
            }
        }

        // Reserve a Link slot for the session.
        let virtual_port = {
            let guard = self.sessions.active.lock().await;
            STREAM_SLOTS
                .iter()
                .copied()
                .find(|slot| !guard.values().any(|s| s.virtual_port == *slot))
                .ok_or_else(|| {
                    "remote_desktop_busy: all remote desktop session slots are in use".to_string()
                })?
        };

        let token = generate_session_token();
        let (mut process, mut lines) = HostProcess::start(&permitted).await?;

        let preferred_codec = match request.config.codec {
            RemoteDesktopCodec::Hevc => Some("auto".to_string()),
            other => Some(other.as_str().to_string()),
        };
        let start_msg = SidecarHostStart {
            protocol: SIDECAR_PROTOCOL,
            token: token.clone(),
            max_width: clamp_optional(request.config.max_width, 640, 7680),
            max_height: clamp_optional(request.config.max_height, 360, 4320),
            fps: clamp_optional(request.config.target_fps, 5, 120),
            bitrate_kbps: clamp_optional(request.config.bitrate_kbps, 500, 100_000),
            preferred_codec,
            audio: request.config.enable_audio,
            view_only: request.config.view_only,
            swap_cmd_ctrl: request.config.swap_cmd_ctrl,
            host_viewer: request.host_viewer,
        };
        let line = serde_json::to_string(&start_msg)
            .map_err(|e| format!("rustdesk_protocol_error: {e}"))?;
        if let Err(error) = process.send(&line).await {
            process.abandon().await;
            return Err(error);
        }

        let ready = tokio::time::timeout(READY_TIMEOUT, async {
            while let Some(raw) = lines.recv().await {
                if let Ok(evt) = serde_json::from_str::<SidecarEvent>(&raw) {
                    match evt {
                        SidecarEvent::Ready {
                            port,
                            rustdesk_port,
                            rustdesk_udp_port,
                            protocol,
                            input,
                            hevc,
                            codecs,
                        } => {
                            if protocol != SIDECAR_PROTOCOL {
                                return Err("rustdesk_protocol_mismatch".to_string());
                            }
                            return Ok((
                                port,
                                rustdesk_port,
                                rustdesk_udp_port,
                                input,
                                hevc,
                                codecs,
                            ));
                        }
                        SidecarEvent::Error { code } => return Err(code),
                        _ => {}
                    }
                }
            }
            Err("rustdesk_exited_before_ready".to_string())
        })
        .await
        .map_err(|_| "rustdesk_start_timeout".to_string());

        let (
            primary_port,
            _rustdesk_local_port,
            rustdesk_udp_local_port,
            _input,
            hevc,
            wire_codecs,
        ) = match ready {
            Ok(Ok(v)) => v,
            Ok(Err(err)) | Err(err) => {
                let detail = process.abandon().await;
                log::error!(
                    "openbitfun-rustdesk host failed before ready: err={err} stderr={}",
                    if detail.is_empty() {
                        "<empty>"
                    } else {
                        &detail
                    }
                );
                if cfg!(windows) && err == "rustdesk_protocol_mismatch" {
                    // The protected copy belongs to an older version.
                    return Err("unlock_windows_setup_required".into());
                }
                if detail.is_empty() {
                    return Err(err);
                }
                return Err(format!("{err}: {detail}"));
            }
        };

        // The Web Viewer uses HTTP and WebSocket over TCP. The native client uses KCP over UDP.
        let local_target_port = if request.host_viewer {
            primary_port
        } else {
            match rustdesk_udp_local_port {
                Some(p) => p,
                None => {
                    process.abandon().await;
                    return Err(
                        "rustdesk_udp_unavailable: sidecar binary does not expose KCP UDP port; reinstall remote desktop runtime"
                            .to_string(),
                    );
                }
            }
        };

        let (tunnel, exposed_port, route_tier) = if let Some(link) = link {
            let tunnel_res = if request.host_viewer {
                HostViewerTcpTunnel::start(Arc::clone(&link), virtual_port, local_target_port)
                    .await
                    .map(HostTunnel::Tcp)
                    .map_err(|e| format!("link_tunnel_failed: {e}"))
            } else {
                HostViewerUdpTunnel::start(Arc::clone(&link), virtual_port, local_target_port)
                    .await
                    .map(HostTunnel::Udp)
                    .map_err(|e| format!("link_udp_tunnel_failed: {e}"))
            };
            let tunnel = match tunnel_res {
                Ok(t) => t,
                Err(err) => {
                    process.abandon().await;
                    return Err(err);
                }
            };
            let route = match request.controller_device_id.as_deref() {
                Some(dev_id) => link.peer_route(dev_id),
                None => None,
            };
            (
                Some(tunnel),
                virtual_port,
                route_tier_from_mesh(route.as_ref()),
            )
        } else {
            // Same-host loopback mode (no Link tunnel required).
            (None, local_target_port, RemoteDesktopRouteTier::DirectLan)
        };

        let telemetry = Arc::new(RwLock::new(SidecarTelemetry::default()));
        let displays = Arc::new(RwLock::new((0u32, Vec::<RemoteDesktopDisplayInfo>::new())));
        let session_id = format!("rd-{}", Uuid::new_v4().simple());
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let controller_name = request
            .controller_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Remote Device".to_string());

        let active_session = ActiveHostSession {
            session_id: session_id.clone(),
            virtual_port,
            controller_name,
            controller_device_id: request.controller_device_id.clone(),
            controller_peer_id,
            view_only: request.config.view_only,
            started_at_ms,
            process,
            tunnel,
            watcher: None,
            telemetry,
            displays,
        };

        self.sessions
            .track(active_session, lines, permitted.clone())
            .await;
        if !permitted() {
            // Withdrawn while the host was starting.
            self.sessions.close(&session_id, false).await;
            return Err(ACCESS_DISABLED.into());
        }
        self.sessions.emit_indicator(remote_control_allowed);

        let codecs: Vec<RemoteDesktopCodec> = wire_codecs
            .iter()
            .filter_map(|c| RemoteDesktopCodec::from_wire(c))
            .collect();
        let codecs = if codecs.is_empty() {
            default_codecs(hevc)
        } else {
            codecs
        };
        let negotiated_codec = if codecs.contains(&request.config.codec) {
            request.config.codec
        } else {
            codecs.first().copied().unwrap_or(RemoteDesktopCodec::Vp9)
        };

        let capabilities = RemoteDesktopCapabilities {
            supported: true,
            remote_control_allowed,
            permissions_granted: true,
            screen_recording_granted: true,
            input_control_granted: !request.config.view_only,
            permission_reason: None,
            platform: host_platform().to_string(),
            codecs,
            supports_444: false,
            supports_audio: true,
            supports_clipboard: !request.config.view_only,
            supports_virtual_display: false,
            supports_privacy_screen: false,
            supports_link_udp: true,
            displays: Vec::new(),
            active_sessions: 1,
            engine: "rustdesk".to_string(),
            rustdesk_installed: true,
            supports_host_viewer: true,
            supports_rustdesk_link: true,
            supports_file_transfer: !request.config.view_only,
            supports_lock_and_disconnect: self.unlock.supports_lock(),
            screen_locked: self.unlock.is_screen_locked(),
        };

        Ok(RemoteDesktopOpenResponse {
            session_id,
            transport_mode: RemoteDesktopTransportMode::RustdeskLink,
            host_viewer_port: request.host_viewer.then_some(exposed_port),
            host_viewer_path: request.host_viewer.then(|| format!("/#v2.{token}")),
            rustdesk_port: (!request.host_viewer).then_some(exposed_port),
            rustdesk_token: (!request.host_viewer).then_some(token),
            codec: negotiated_codec,
            chroma_444: false,
            active_display: None,
            displays: Vec::new(),
            route_tier,
            capabilities,
        })
    }

    /// Handles control RPCs (live stats, explicit lock-and-disconnect).
    pub async fn control_session(
        &self,
        request: RemoteDesktopControlRequest,
        remote_control_allowed: bool,
        link_provider: Option<&dyn LinkProvider>,
    ) -> Result<RemoteDesktopControlResponse, String> {
        if !remote_control_allowed || !(self.permission_check)() {
            return Err("remote_control_disabled".to_string());
        }
        let permitted = self.permitted(remote_control_allowed);
        if !permitted() {
            return Err(ACCESS_DISABLED.into());
        }

        match request.control {
            RemoteDesktopControlAction::GetStats => {
                let (telemetry, displays, controller_device_id) = {
                    let guard = self.sessions.active.lock().await;
                    let session = guard
                        .get(&request.session_id)
                        .ok_or_else(|| "remote_desktop_session_not_found".to_string())?;
                    (
                        session
                            .telemetry
                            .read()
                            .map(|t| t.clone())
                            .unwrap_or_default(),
                        session
                            .displays
                            .read()
                            .map(|d| d.clone())
                            .unwrap_or_default(),
                        session.controller_device_id.clone(),
                    )
                };
                let route_tier = match (link_provider.and_then(|p| p.link()), controller_device_id)
                {
                    (Some(link), Some(dev_id)) => {
                        let route = link.peer_route(&dev_id);
                        route_tier_from_mesh(route.as_ref())
                    }
                    _ => RemoteDesktopRouteTier::DirectLan,
                };
                let active_display = displays
                    .1
                    .get(displays.0 as usize)
                    .or_else(|| displays.1.first())
                    .cloned();
                let codec = RemoteDesktopCodec::from_wire(&telemetry.codec)
                    .unwrap_or(RemoteDesktopCodec::Vp9);
                Ok(RemoteDesktopControlResponse {
                    ok: true,
                    active_display,
                    displays: if displays.1.is_empty() {
                        None
                    } else {
                        Some(displays.1)
                    },
                    stats: Some(RemoteDesktopStats {
                        fps: telemetry.fps,
                        bitrate_kbps: telemetry.bitrate_kbps,
                        rtt_ms: telemetry.rtt_ms,
                        packet_loss_pct: 0.0,
                        codec,
                        chroma_444: false,
                        width: telemetry.width,
                        height: telemetry.height,
                        route_tier,
                        transport_mode: RemoteDesktopTransportMode::RustdeskLink,
                        hardware_encoder: Some(telemetry.hardware_encoder),
                        encode_ms: telemetry.encode_ms,
                        decode_ms: telemetry.decode_ms,
                        frames_encoded: telemetry.frames_encoded,
                        frames_presented: telemetry.frames_presented,
                        frames_dropped: telemetry.frames_dropped,
                        target_kbps: telemetry.target_kbps,
                        frames_skipped_idle: 0,
                        secure_desktop_active: self.unlock.is_screen_locked(),
                        audio_enabled: telemetry.audio,
                        privacy_screen_active: false,
                    }),
                    ..Default::default()
                })
            }
            RemoteDesktopControlAction::LockAndDisconnect => {
                let closing = self.sessions.closing.read().await;
                let session = {
                    let mut guard = self.sessions.active.lock().await;
                    let removed = guard
                        .remove(&request.session_id)
                        .ok_or_else(|| "remote_desktop_session_not_found".to_string())?;
                    if removed.view_only {
                        guard.insert(request.session_id.clone(), removed);
                        return Err("view_only_session".to_string());
                    }
                    self.sessions.update_status(&guard);
                    removed
                };
                self.sessions.emit_indicator(remote_control_allowed);
                session.shutdown().await;
                drop(closing);
                self.unlock.lock_current(permitted).await?;
                Ok(RemoteDesktopControlResponse {
                    ok: true,
                    notice: Some("locked".to_string()),
                    ..Default::default()
                })
            }
        }
    }

    pub async fn close_session(
        &self,
        request: RemoteDesktopCloseRequest,
        remote_control_allowed: bool,
    ) -> RemoteDesktopCloseResponse {
        RemoteDesktopCloseResponse {
            closed: self
                .sessions
                .close(&request.session_id, remote_control_allowed)
                .await,
        }
    }

    /// Ends every session, including those that another task is already closing.
    pub async fn close_all(&self, remote_control_allowed: bool) {
        let drained: Vec<ActiveHostSession> = {
            let mut guard = self.sessions.active.lock().await;
            let list = guard.drain().map(|(_, v)| v).collect();
            self.sessions.update_status(&guard);
            list
        };
        self.sessions.emit_indicator(remote_control_allowed);
        for session in drained {
            session.shutdown().await;
        }
        drop(self.sessions.closing.write().await);
    }
}

/// Follows one session's telemetry and ends the session when its host is gone
/// or the viewer stays away, or when remote control or remote desktop access has
/// been withdrawn.
async fn watch_session(
    sessions: Arc<Sessions>,
    session_id: String,
    mut lines: HostLines,
    mut tunnel: Option<TunnelLink>,
    telemetry: Arc<RwLock<SidecarTelemetry>>,
    displays: Arc<RwLock<(u32, Vec<RemoteDesktopDisplayInfo>)>>,
    permitted: impl Fn() -> bool + Send + Sync + 'static,
) {
    let mut access = tokio::time::interval(ACCESS_CHECK_INTERVAL);
    access.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A force-quit controller cannot send remote_desktop_close.
    let mut viewer_closed = tunnel
        .as_mut()
        .map(|t| std::mem::replace(&mut t.viewer_closed, Box::pin(std::future::pending())))
        .unwrap_or_else(|| Box::pin(std::future::pending()));
    // Runs while the service replaces the host.
    let move_limit = tokio::time::sleep(MOVE_TIMEOUT);
    tokio::pin!(move_limit);
    let mut moving = false;
    let reason = loop {
        let raw = tokio::select! {
            line = lines.recv() => match line {
                Some(line) => line,
                None => break "sidecar_exited",
            },
            _ = &mut viewer_closed => break "viewer_disconnected",
            _ = access.tick() => {
                if permitted() {
                    continue;
                }
                break "access_withdrawn";
            }
            _ = &mut move_limit, if moving => break "host_did_not_follow",
        };
        match serde_json::from_str::<SidecarEvent>(&raw) {
            Ok(SidecarEvent::Stats { stats }) => {
                if let Ok(mut t) = telemetry.write() {
                    *t = stats;
                }
            }
            Ok(SidecarEvent::Layout {
                active,
                displays: list,
            }) => {
                if let Ok(mut d) = displays.write() {
                    *d = (
                        active,
                        list.into_iter().map(SidecarDisplay::into_domain).collect(),
                    );
                }
            }
            Ok(SidecarEvent::Error { code }) => {
                log::warn!("openbitfun-rustdesk host reported error: {code}");
            }
            Ok(SidecarEvent::HostMoved) => {
                log::info!("Remote desktop session {session_id} moves to another Windows session");
                moving = true;
                move_limit
                    .as_mut()
                    .reset(tokio::time::Instant::now() + MOVE_TIMEOUT);
            }
            Ok(SidecarEvent::Ready {
                port,
                rustdesk_udp_port,
                ..
            }) => {
                moving = false;
                if !tunnel
                    .as_ref()
                    .is_some_and(|t| t.follow(port, rustdesk_udp_port))
                {
                    break "host_moved_without_tunnel";
                }
                log::info!("Remote desktop session {session_id} continues with a new host");
            }
            Ok(SidecarEvent::Other) | Err(_) => {}
        }
    };
    // Closing a session aborts its watcher, which is this task.
    let allowed = permitted();
    tokio::spawn(async move {
        if sessions.close(&session_id, allowed).await {
            log::info!("Ended remote desktop session {session_id}: reason={reason}");
        }
    });
    // Keep draining so the host is never blocked while it shuts down.
    while lines.recv().await.is_some() {}
}

/// Local-only OS permission check/request invoked from Device Settings on this machine.
pub async fn local_setup(
    allowed: bool,
    action: RemoteDesktopSetupAction,
) -> Result<RemoteDesktopLocalSetupStatus, String> {
    if !allowed {
        return Err("remote_control_disabled".to_string());
    }
    let (req_screen, req_input) = match action {
        RemoteDesktopSetupAction::Check => (false, false),
        RemoteDesktopSetupAction::RequestScreen => (true, false),
        RemoteDesktopSetupAction::RequestInput => (false, true),
    };
    let probe = run_sidecar_probe(req_screen, req_input).await?;
    if probe.portal {
        return Ok(RemoteDesktopLocalSetupStatus::PortalConsent);
    }
    if !probe.screen {
        return Ok(RemoteDesktopLocalSetupStatus::NeedsScreen);
    }
    if !probe.input {
        return Ok(RemoteDesktopLocalSetupStatus::NeedsInput);
    }
    Ok(RemoteDesktopLocalSetupStatus::Ready)
}

/// Whether a session started now could capture the screen and control input.
/// Asked in a new process, so it also sees grants this process does not yet.
pub async fn local_access() -> Result<(bool, bool), String> {
    let probe = run_sidecar_probe(false, false).await?;
    Ok((probe.screen, probe.input))
}

/// Sidecars up to `v1.5.5-obf.14` print messages before the answer on Windows, for
/// example while the login is disconnected.
fn parse_probe(stdout: &str) -> serde_json::Result<SidecarProbe> {
    let answer = stdout.lines().rfind(|line| line.starts_with('{'));
    serde_json::from_str(answer.unwrap_or(stdout))
}

async fn run_sidecar_probe(
    request_screen: bool,
    request_input: bool,
) -> Result<SidecarProbe, String> {
    let bin = find_rustdesk_binary().ok_or_else(|| "rustdesk_not_installed".to_string())?;
    let mut cmd = create_tokio_command(&bin.executable);
    cmd.arg("--probe").current_dir(&bin.work_dir);
    if request_screen {
        cmd.arg("--request-screen");
    }
    if request_input {
        cmd.arg("--request-input");
    }
    let out = tokio::time::timeout(PROBE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            log::warn!(
                "openbitfun-rustdesk probe ({}) timed out after {:?}",
                bin.executable.display(),
                PROBE_TIMEOUT
            );
            "rustdesk_probe_timeout".to_string()
        })?
        .map_err(|e| {
            log::warn!(
                "openbitfun-rustdesk probe ({}) failed to spawn: {}",
                bin.executable.display(),
                e
            );
            format!("rustdesk_probe_failed: {e}")
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let summary: String = stderr
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" | ")
            .chars()
            .take(300)
            .collect();
        log::warn!(
            "openbitfun-rustdesk probe ({}) exited with status={}: {}",
            bin.executable.display(),
            out.status,
            if summary.is_empty() {
                "<empty stderr>"
            } else {
                &summary
            }
        );
        return Err(if summary.is_empty() {
            format!("rustdesk_probe_failed: status={}", out.status)
        } else {
            format!("rustdesk_probe_failed: status={} ({summary})", out.status)
        });
    }
    let parsed = parse_probe(&String::from_utf8_lossy(&out.stdout)).map_err(|e| {
        log::warn!(
            "openbitfun-rustdesk probe ({}) returned invalid JSON: {}",
            bin.executable.display(),
            e
        );
        format!("rustdesk_probe_invalid_json: {e}")
    })?;
    if parsed.protocol != SIDECAR_PROTOCOL {
        return Err("rustdesk_protocol_mismatch".to_string());
    }
    // The probe looks for a display in the user's own session. A disconnected one
    // has none, but the service shows the sign-in screen.
    #[cfg(target_os = "windows")]
    let parsed = SidecarProbe {
        screen: parsed.screen || crate::unlock::windows::disconnected(),
        ..parsed
    };
    Ok(parsed)
}

fn default_codecs(hevc: bool) -> Vec<RemoteDesktopCodec> {
    let mut list = Vec::with_capacity(6);
    if hevc {
        list.push(RemoteDesktopCodec::Hevc);
    }
    list.push(RemoteDesktopCodec::H264);
    list.push(RemoteDesktopCodec::Vp9);
    list.push(RemoteDesktopCodec::Vp8);
    list.push(RemoteDesktopCodec::Av1);
    list.push(RemoteDesktopCodec::Jpeg);
    list
}

fn host_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

fn clamp_optional(value: u32, min: u32, max: u32) -> u32 {
    if value == 0 {
        0
    } else {
        value.clamp(min, max)
    }
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unlock::ScreenState;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Held by tests that start a sidecar, because one of them replaces it.
    static SIDECAR: Mutex<()> = Mutex::const_new(());

    #[tokio::test]
    async fn inspect_reports_rustdesk_engine_and_cross_platform_codecs() {
        let _sidecar = SIDECAR.lock().await;
        let mgr = RemoteDesktopHostManager::new();
        let caps = mgr.inspect(true, false).await;
        if find_rustdesk_binary().is_some() {
            assert!(caps.supported);
            assert!(caps.rustdesk_installed);
            assert!(caps.supports_rustdesk_link);
            assert!(caps.supports_host_viewer);
            assert!(caps.supports_file_transfer);
            assert_eq!(caps.engine, "rustdesk");
            assert!(caps.codecs.contains(&RemoteDesktopCodec::Vp9));
            assert!(caps.codecs.contains(&RemoteDesktopCodec::Vp8));
            assert!(caps.codecs.contains(&RemoteDesktopCodec::Av1));
            assert!(caps.codecs.contains(&RemoteDesktopCodec::Jpeg));
        }
    }

    #[test]
    fn the_probe_answer_is_found_after_messages() {
        let answer = r#"{"protocol":2,"input":true,"screen":true,"portal":false,"hevc":false}"#;
        for stdout in [
            format!("{answer}\r\n"),
            format!("Display got from gdi\r\n{answer}\r\n"),
        ] {
            assert!(parse_probe(&stdout).unwrap().screen);
        }
        for stdout in ["", "Display got from gdi\n"] {
            assert!(parse_probe(stdout).is_err());
        }
    }

    #[tokio::test]
    async fn open_rejects_when_remote_control_disabled() {
        let mgr = RemoteDesktopHostManager::new();
        let err = mgr
            .open_session(RemoteDesktopOpenRequest::default(), false, None)
            .await
            .unwrap_err();
        assert!(err.starts_with("remote_control_disabled"));
    }

    #[tokio::test]
    async fn open_needs_access_and_refuses_to_only_view_a_locked_host() {
        let tmp = tempfile::tempdir().unwrap();
        let mut unlock = RemoteUnlockManager::with_dir(tmp.path().to_path_buf());
        let locked = Arc::new(AtomicBool::new(true));
        let locked_c = Arc::clone(&locked);
        unlock.screen_override = Some(Arc::new(move || {
            if locked_c.load(Ordering::Relaxed) {
                ScreenState::Locked
            } else {
                ScreenState::Available
            }
        }));
        let mgr = RemoteDesktopHostManager::with_unlock(Arc::new(unlock), || true);
        let open = |view_only| {
            let mut req = RemoteDesktopOpenRequest::default();
            req.config.view_only = view_only;
            mgr.open_session(req, true, None)
        };

        // Off by default: neither viewing nor an unlocked screen is an exception.
        for is_locked in [true, false] {
            locked.store(is_locked, Ordering::Relaxed);
            for view_only in [false, true] {
                assert_eq!(open(view_only).await.unwrap_err(), ACCESS_DISABLED);
            }
        }
        locked.store(true, Ordering::Relaxed);
        std::fs::write(
            tmp.path().join("device_identity.remote-unlock-enabled"),
            "1",
        )
        .unwrap();
        let err = open(true).await.unwrap_err();
        assert!(err.starts_with("remote_desktop_locked_view_only"), "{err}");
    }

    /// A real host process at the lock screen, and the switch a second OpenBitFun
    /// process turns off.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_locked_host_opens_and_withdrawing_access_ends_the_session() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("device_identity.remote-unlock-enabled");
        let ended = tmp.path().join("ended");
        let host = tmp.path().join("host.sh");
        std::fs::write(
            &host,
            format!(
                "#!/bin/sh\nread start\necho '{{\"type\":\"ready\",\"port\":1,\"rustdeskUdpPort\":2,\"protocol\":{SIDECAR_PROTOCOL},\"input\":true,\"hevc\":false}}'\ncat >/dev/null\ntouch '{}'\n",
                ended.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _sidecar = SIDECAR.lock().await;
        std::env::set_var("OPENBITFUN_RUSTDESK_BIN", &host);

        let mut unlock = RemoteUnlockManager::with_dir(tmp.path().to_path_buf());
        unlock.screen_override = Some(Arc::new(|| ScreenState::Locked));
        let mgr = RemoteDesktopHostManager::with_unlock(Arc::new(unlock), || true);
        for (host_viewer, by_this_process) in [(false, false), (true, true)] {
            std::fs::write(&marker, "1").unwrap();
            let _ = std::fs::remove_file(&ended);
            let request = RemoteDesktopOpenRequest {
                host_viewer,
                ..Default::default()
            };
            let opened = mgr.open_session(request, true, None).await.unwrap();
            assert_eq!(
                opened.transport_mode,
                RemoteDesktopTransportMode::RustdeskLink
            );
            if host_viewer {
                assert_eq!(opened.host_viewer_port, Some(1));
                assert!(opened
                    .host_viewer_path
                    .as_deref()
                    .unwrap()
                    .starts_with("/#v2."));
                assert!(opened.rustdesk_port.is_none() && opened.rustdesk_token.is_none());
            } else {
                assert_eq!(opened.rustdesk_port, Some(2));
                assert!(opened.rustdesk_token.is_some());
                assert!(opened.host_viewer_port.is_none() && opened.host_viewer_path.is_none());
            }
            assert!(opened.capabilities.screen_locked);
            assert_eq!(mgr.host_status(true).active_sessions.len(), 1);
            if by_this_process {
                let request = RemoteDesktopSetUnlockRequest::default();
                assert!(!mgr.set_access(request).await.unwrap().enabled);
            } else {
                std::fs::remove_file(&marker).unwrap();
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !mgr.host_status(true).active_sessions.is_empty() || !ended.exists() {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();
            }
            assert!(mgr.host_status(true).active_sessions.is_empty());
            assert!(ended.exists(), "the host must see its input close");
            let control = RemoteDesktopControlRequest {
                session_id: opened.session_id,
                control: RemoteDesktopControlAction::GetStats,
            };
            assert_eq!(
                mgr.control_session(control, true, None).await.unwrap_err(),
                ACCESS_DISABLED
            );
        }
        std::env::remove_var("OPENBITFUN_RUSTDESK_BIN");
    }

    /// Everything a controller's request passes, for a login whose Remote Desktop
    /// window was closed.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "disconnects this session and installs the system service; requires an isolated Windows VM without automatic sign-in, an elevated process and the packaged binaries next to this test"]
    async fn a_disconnected_windows_login_opens_at_the_sign_in_screen() {
        use crate::system_service::windows::ensure_installed;
        use crate::unlock::windows::disconnected;

        let _sidecar = SIDECAR.lock().await;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("device_identity.remote-unlock-enabled"),
            "1",
        )
        .unwrap();
        let unlock = RemoteUnlockManager::with_dir(tmp.path().to_path_buf());
        let mgr = RemoteDesktopHostManager::with_unlock(Arc::new(unlock), || true);
        ensure_installed("").await.unwrap();
        if !disconnected() {
            let left = create_tokio_command("tsdiscon").status().await.unwrap();
            assert!(left.success());
        }
        tokio::time::timeout(Duration::from_secs(20), async {
            while !disconnected() || mgr.unlock.preflight(false).await.is_err() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();

        let caps = mgr.inspect(true, true).await;
        assert!(caps.supported && caps.screen_locked, "{caps:?}");
        assert_eq!(caps.permission_reason, None);
        let opened = mgr
            .open_session(RemoteDesktopOpenRequest::default(), true, None)
            .await
            .unwrap();
        assert!(opened.capabilities.screen_locked);
        assert!(mgr.sessions.close(&opened.session_id, true).await);
    }

    #[cfg(unix)]
    mod lifecycle {
        use super::*;
        use tokio::net::{TcpListener, TcpStream};
        use tokio::time::{sleep, timeout};

        // Real forwarding and a child that exits on input or stdin EOF, without starting capture.
        async fn fixture(
            sessions: &Arc<Sessions>,
            id: &str,
            grace: Duration,
        ) -> (std::net::SocketAddr, TcpListener) {
            running(sessions, id, grace, "read _").await
        }

        async fn running(
            sessions: &Arc<Sessions>,
            id: &str,
            grace: Duration,
            host: &str,
        ) -> (std::net::SocketAddr, TcpListener) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let tunnel =
                HostViewerTcpTunnel::loopback(listener, server.local_addr().unwrap().port(), grace);
            let mut command = create_tokio_command("sh");
            command.args(["-c", host]);
            let (process, lines) = HostProcess::spawn(command).unwrap();
            let session = ActiveHostSession {
                session_id: id.to_string(),
                virtual_port: address.port(),
                controller_name: "phone".into(),
                controller_device_id: Some("phone-1".into()),
                controller_peer_id: Some(7),
                view_only: true,
                started_at_ms: 0,
                process,
                tunnel: Some(HostTunnel::Tcp(tunnel)),
                watcher: None,
                telemetry: Arc::default(),
                displays: Arc::default(),
            };
            sessions.track(session, lines, || true).await;
            (address, server)
        }

        async fn wait_empty(sessions: &Sessions) {
            timeout(Duration::from_secs(3), async {
                while !sessions.status(true).active_sessions.is_empty() {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("host still lists an abandoned viewer");
        }

        #[tokio::test]
        async fn the_viewer_reaches_the_host_that_continues_in_another_session() {
            timeout(Duration::from_secs(5), async {
                let sessions = Arc::new(Sessions::default());
                let next = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let host = format!(
                    "read _; echo '{{\"type\":\"hostMoved\"}}'; echo '{{\"type\":\"ready\",\"port\":{},\"protocol\":{SIDECAR_PROTOCOL},\"input\":true,\"hevc\":false}}'; read _",
                    next.local_addr().unwrap().port()
                );
                let (addr, server) =
                    running(&sessions, "rd", Duration::from_secs(60), &host).await;
                let _before = TcpStream::connect(addr).await.unwrap();
                server.accept().await.unwrap();
                sessions
                    .active
                    .lock()
                    .await
                    .get_mut("rd")
                    .unwrap()
                    .process
                    .send("move")
                    .await
                    .unwrap();
                // The same address, once the new host has reported its port.
                loop {
                    let _again = TcpStream::connect(addr).await.unwrap();
                    tokio::select! {
                        moved = next.accept() => break drop(moved.unwrap()),
                        old = server.accept() => drop(old.unwrap()),
                    }
                    sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(sessions.status(true).active_sessions.len(), 1);
            })
            .await
            .unwrap();
        }

        #[tokio::test]
        async fn abandoned_start_and_child_exit_release_the_session() {
            let sessions = Arc::new(Sessions::default());
            let (addr, _server) = fixture(&sessions, "pending", Duration::from_millis(100)).await;
            sessions.retire_abandoned("phone-1", None, true).await;
            assert_eq!(sessions.status(true).active_sessions.len(), 1);
            wait_empty(&sessions).await;
            assert!(TcpStream::connect(addr).await.is_err());
            let _second = fixture(&sessions, "exited", Duration::from_secs(60)).await;
            sessions
                .active
                .lock()
                .await
                .get_mut("exited")
                .unwrap()
                .process
                .send("exit")
                .await
                .unwrap();
            wait_empty(&sessions).await;
            assert!(!sessions.close("exited", true).await);
        }

        #[tokio::test]
        async fn only_last_disconnect_starts_expiry_and_reconnect_cancels_it() {
            timeout(Duration::from_secs(4), async {
                let sessions = Arc::new(Sessions::default());
                let grace = Duration::from_millis(150);
                let (addr, server) = fixture(&sessions, "rd", grace).await;
                let stream = TcpStream::connect(addr).await.unwrap();
                let viewer = server.accept().await.unwrap();
                let asset = TcpStream::connect(addr).await.unwrap();
                drop(server.accept().await.unwrap());
                drop(asset);
                sleep(grace * 2).await;
                sessions.retire_abandoned("phone-1", None, true).await;
                assert_eq!(sessions.status(true).active_sessions.len(), 1);
                drop((stream, viewer));
                sleep(Duration::from_millis(30)).await;
                let retry = TcpStream::connect(addr).await.unwrap();
                let second = server.accept().await.unwrap();
                sleep(grace * 2).await;
                assert_eq!(sessions.status(true).active_sessions.len(), 1);
                drop((retry, second));
                wait_empty(&sessions).await;
                assert!(TcpStream::connect(addr).await.is_err());
            })
            .await
            .unwrap();
        }

        #[tokio::test]
        async fn restart_replaces_half_open_tcp_only_after_a_confirmed_peer_change() {
            let sessions = Arc::new(Sessions::default());
            let (addr, server) = fixture(&sessions, "rd", Duration::from_secs(60)).await;
            let _stream = TcpStream::connect(addr).await.unwrap();
            let _viewer = timeout(Duration::from_secs(2), server.accept())
                .await
                .unwrap()
                .unwrap();
            sessions.retire_abandoned("phone-2", Some(8), true).await;
            sessions.retire_abandoned("phone-1", None, true).await;
            sessions.retire_abandoned("phone-1", Some(7), true).await;
            assert_eq!(sessions.status(true).active_sessions.len(), 1);
            // No EOF from either side of the old stream.
            sessions.retire_abandoned("phone-1", Some(8), true).await;
            assert!(sessions.status(true).active_sessions.is_empty());
            assert!(TcpStream::connect(addr).await.is_err());
        }

        #[tokio::test]
        async fn reopen_only_replaces_a_detached_viewer_from_the_same_device() {
            let sessions = Arc::new(Sessions::default());
            let (addr, server) = fixture(&sessions, "rd", Duration::from_secs(60)).await;
            let stream = TcpStream::connect(addr).await.unwrap();
            drop(
                timeout(Duration::from_secs(2), server.accept())
                    .await
                    .unwrap()
                    .unwrap(),
            );
            drop(stream);
            sleep(Duration::from_millis(50)).await;
            sessions.retire_abandoned("phone-2", None, true).await;
            assert_eq!(sessions.status(true).active_sessions.len(), 1);
            sessions.retire_abandoned("phone-1", None, true).await;
            assert!(sessions.status(true).active_sessions.is_empty());
            assert!(TcpStream::connect(addr).await.is_err());
        }
    }
}
