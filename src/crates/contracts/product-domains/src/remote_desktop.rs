//! Remote Desktop signaling for RustDesk over OpenBitFun Link.
//! RustDesk carries media, clipboard and file transfers within the session.

use serde::{Deserialize, Serialize};

/// Capability advertised in OBP `hello` / `/obp/mesh/info` when a host supports
/// Remote Desktop signaling and media.
pub const REMOTE_DESKTOP_CAPABILITY: &str = "remote_desktop_v1";

/// Keep OS permission prompts and desktop access settings on the local device.
/// Do not forward them even for a peer to reject.
pub fn is_local_desktop_setting(command: &str) -> bool {
    matches!(
        command,
        "remote_desktop_set_unlock"
            | "remote_desktop_unlock_status"
            | "remote_desktop_local_setup"
            | "permission_guide"
    )
}

/// Event emitted to the controlled device's own UI (`owner` scope only) when an
/// incoming remote desktop session starts, updates, or stops.
pub const REMOTE_DESKTOP_HOST_INDICATOR_EVENT: &str = "remote-desktop://host-indicator";

/// Event emitted to the desktop controller's own UI (`owner` scope only) when a
/// native RustDesk desktop window exits.
pub const REMOTE_DESKTOP_VIEWER_CLOSED_EVENT: &str = "remote-desktop://viewer-closed";

/// Supported video codecs negotiated between host and viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RemoteDesktopCodec {
    H264,
    #[default]
    Hevc,
    Vp9,
    Vp8,
    Av1,
    /// Display-only codec reported after a WebCodecs fallback.
    Jpeg,
}

impl RemoteDesktopCodec {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Vp9 => "vp9",
            Self::Vp8 => "vp8",
            Self::Av1 => "av1",
            Self::Jpeg => "jpeg",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "h264" | "avc" => Some(Self::H264),
            "hevc" | "h265" => Some(Self::Hevc),
            "vp9" => Some(Self::Vp9),
            "vp8" => Some(Self::Vp8),
            "av1" => Some(Self::Av1),
            "jpeg" | "mjpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }
}

/// The RustDesk transport identifier carried by session requests and responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDesktopTransportMode {
    #[default]
    RustdeskLink,
}

/// Link route tier driving adaptive UI indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDesktopRouteTier {
    DirectLan,
    DirectWan,
    RelayedPeer,
    RelayedServer,
    #[default]
    Unknown,
}

/// Information about one physical or virtual display on the controlled host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopDisplayInfo {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub refresh_hz: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
    pub origin_x: i32,
    pub origin_y: i32,
}

/// Host capabilities reported before or during session setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopCapabilities {
    pub supported: bool,
    pub remote_control_allowed: bool,
    pub permissions_granted: bool,
    pub screen_recording_granted: bool,
    pub input_control_granted: bool,
    pub permission_reason: Option<String>,
    pub platform: String,
    pub codecs: Vec<RemoteDesktopCodec>,
    pub supports_444: bool,
    pub supports_audio: bool,
    pub supports_clipboard: bool,
    pub supports_virtual_display: bool,
    pub supports_privacy_screen: bool,
    pub supports_link_udp: bool,
    pub displays: Vec<RemoteDesktopDisplayInfo>,
    pub active_sessions: u32,
    pub engine: String,
    /// `true` when the isolated RustDesk sidecar (`openbitfun-rustdesk`) is installed on this host.
    pub rustdesk_installed: bool,
    /// `true` when this host can serve the embedded RustDesk web viewer over Link
    /// for phones and desktops without the native RustDesk client.
    pub supports_host_viewer: bool,
    pub supports_rustdesk_link: bool,
    /// File exchange through the RustDesk session.
    pub supports_file_transfer: bool,
    /// An explicit lock of the host's current interactive login, confirmed by the OS.
    pub supports_lock_and_disconnect: bool,
    /// `true` when the host OS currently reports an active lock screen / secure desktop.
    pub screen_locked: bool,
}

/// Request for `remote_desktop_capabilities`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopCapabilitiesRequest {
    pub include_displays: bool,
}

/// Only a deliberate action in local device settings may ask the OS for access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDesktopSetupAction {
    Check,
    RequestScreen,
    RequestInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDesktopLocalSetupRequest {
    pub action: RemoteDesktopSetupAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDesktopLocalSetupStatus {
    Ready,
    NeedsScreen,
    NeedsInput,
    PortalConsent,
}

/// Session configuration sent by the viewer when opening a session.
///
/// `0` for `max_width`, `max_height`, `target_fps`, or `bitrate_kbps` defers to
/// RustDesk's built-in adaptive resolution / frame-rate / ABR defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopSessionConfig {
    pub display_id: Option<String>,
    pub max_width: u32,
    pub max_height: u32,
    pub target_fps: u32,
    pub bitrate_kbps: u32,
    pub codec: RemoteDesktopCodec,
    pub chroma_444: bool,
    pub enable_audio: bool,
    pub enable_clipboard: bool,
    pub privacy_screen: bool,
    pub virtual_display: bool,
    pub transport_mode: RemoteDesktopTransportMode,
    /// When `true`, viewer prefers mapping macOS Cmd <-> Windows/Linux Ctrl.
    pub swap_cmd_ctrl: bool,
    /// A view-only session cannot inject input or access the clipboard or files.
    pub view_only: bool,
}

impl Default for RemoteDesktopSessionConfig {
    fn default() -> Self {
        Self {
            display_id: None,
            max_width: 0,
            max_height: 0,
            target_fps: 0,
            bitrate_kbps: 0,
            codec: RemoteDesktopCodec::Hevc,
            chroma_444: false,
            enable_audio: true,
            enable_clipboard: true,
            privacy_screen: false,
            virtual_display: false,
            transport_mode: RemoteDesktopTransportMode::RustdeskLink,
            swap_cmd_ctrl: false,
            view_only: false,
        }
    }
}

/// Request for `remote_desktop_open` (sent to the controlled host via OBP / `fleet_call`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopOpenRequest {
    /// Human-readable controller device name for the controlled host's indicator banner.
    pub controller_name: Option<String>,
    /// Controller device id (for Link route monitoring on the host).
    pub controller_device_id: Option<String>,
    /// Request the RustDesk Web Viewer over Link TCP instead of a native client over KCP.
    pub host_viewer: bool,
    pub config: RemoteDesktopSessionConfig,
}

/// Response from `remote_desktop_open`.
#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDesktopOpenResponse {
    pub session_id: String,
    pub transport_mode: RemoteDesktopTransportMode,
    /// Link TCP endpoint for the RustDesk Web Viewer.
    pub host_viewer_port: Option<u16>,
    /// Private, session-scoped path for the controller's loopback web viewer tunnel.
    pub host_viewer_path: Option<String>,
    /// Link UDP endpoint for a native RustDesk client using KCP.
    pub rustdesk_port: Option<u16>,
    /// One-time password authenticating the native RustDesk client.
    pub rustdesk_token: Option<String>,
    /// Effective negotiated codec & display info.
    pub codec: RemoteDesktopCodec,
    pub chroma_444: bool,
    pub active_display: Option<RemoteDesktopDisplayInfo>,
    pub displays: Vec<RemoteDesktopDisplayInfo>,
    pub route_tier: RemoteDesktopRouteTier,
    pub capabilities: RemoteDesktopCapabilities,
}

impl std::fmt::Debug for RemoteDesktopOpenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteDesktopOpenResponse")
            .field("session_id", &self.session_id)
            .field("transport_mode", &self.transport_mode)
            .field("host_viewer_port", &self.host_viewer_port)
            .field("rustdesk_port", &self.rustdesk_port)
            .field("has_rustdesk_token", &self.rustdesk_token.is_some())
            .field("codec", &self.codec)
            .field("route_tier", &self.route_tier)
            .finish()
    }
}

/// Session management only. RustDesk handles input, clipboard and file transfers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "action")]
pub enum RemoteDesktopControlAction {
    GetStats,
    /// One explicit controller action. An ordinary close never requests a lock.
    LockAndDisconnect,
}

/// Request for `remote_desktop_control`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDesktopControlRequest {
    pub session_id: String,
    pub control: RemoteDesktopControlAction,
}

/// Response from `remote_desktop_control`.
#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopControlResponse {
    pub ok: bool,
    pub active_display: Option<RemoteDesktopDisplayInfo>,
    pub displays: Option<Vec<RemoteDesktopDisplayInfo>>,
    pub stats: Option<RemoteDesktopStats>,
    pub notice: Option<String>,
}

impl std::fmt::Debug for RemoteDesktopControlResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteDesktopControlResponse")
            .field("ok", &self.ok)
            .finish_non_exhaustive()
    }
}

/// Request for `remote_desktop_close`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopCloseRequest {
    pub session_id: String,
    pub reason: Option<String>,
}

/// Response from `remote_desktop_close`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopCloseResponse {
    pub closed: bool,
}

/// Live telemetry reported to the viewer HUD.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopStats {
    pub fps: f32,
    pub bitrate_kbps: u32,
    pub rtt_ms: u32,
    pub packet_loss_pct: f32,
    pub codec: RemoteDesktopCodec,
    pub chroma_444: bool,
    pub width: u32,
    pub height: u32,
    pub route_tier: RemoteDesktopRouteTier,
    pub transport_mode: RemoteDesktopTransportMode,
    /// Absent until the active encoder is known.
    pub hardware_encoder: Option<bool>,
    pub encode_ms: f32,
    pub decode_ms: f32,
    pub frames_encoded: u64,
    pub frames_presented: u64,
    pub frames_dropped: u64,
    pub target_kbps: u32,
    pub frames_skipped_idle: u64,
    pub secure_desktop_active: bool,
    pub audio_enabled: bool,
    pub privacy_screen_active: bool,
}

/// Active incoming remote desktop session summary shown on the controlled device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopHostSessionInfo {
    pub session_id: String,
    pub view_only: bool,
    pub controller_name: String,
    pub controller_device_id: Option<String>,
    pub started_at_ms: u64,
    pub display_name: String,
    pub transport_mode: RemoteDesktopTransportMode,
    pub route_tier: RemoteDesktopRouteTier,
    pub privacy_screen_active: bool,
}

/// Response from `remote_desktop_host_status` (`ControllerLocal`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopHostStatusResponse {
    pub active_sessions: Vec<RemoteDesktopHostSessionInfo>,
    pub remote_control_allowed: bool,
}

/// Request for `remote_desktop_local_viewer_open` (`ControllerLocal` on native Desktop).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopLocalViewerOpenRequest {
    pub target_device_id: String,
    pub target_device_name: String,
    pub config: RemoteDesktopSessionConfig,
    /// Active controller UI color scheme (`"dark"` or `"light"`), forwarded to the native
    /// RustDesk window so its chrome matches OpenBitFun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Active controller UI locale (e.g. `"zh-CN"`, `"en-US"`, `"zh-TW"`), forwarded to the
    /// native RustDesk window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Localized window title computed by the controller UI (e.g. `"Mini · 远程桌面"` /
    /// `"Mini · Remote Desktop"`). When absent the viewer uses the locale to build a title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
}

/// Response from `remote_desktop_local_viewer_open`.
#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopLocalViewerOpenResponse {
    pub viewer_id: String,
    pub session_id: String,
    /// Private session URL served at the controller's loopback address (empty when
    /// `native_window == true` because the native RustDesk Flutter window connects directly).
    /// Never log the fragment, which contains the session token.
    pub viewer_url: String,
    /// `true` when the desktop controller launched the native RustDesk Flutter window
    /// directly instead of hosting a loopback WebView URL.
    #[serde(default)]
    pub native_window: bool,
    pub transport_mode: RemoteDesktopTransportMode,
    pub route_tier: RemoteDesktopRouteTier,
    pub codec: RemoteDesktopCodec,
    pub chroma_444: bool,
    pub active_display: Option<RemoteDesktopDisplayInfo>,
    pub displays: Vec<RemoteDesktopDisplayInfo>,
    /// Whether the host was at its lock screen when the session opened.
    pub screen_locked: bool,
    pub supports_file_transfer: bool,
    pub supports_lock_and_disconnect: bool,
}

impl std::fmt::Debug for RemoteDesktopLocalViewerOpenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteDesktopLocalViewerOpenResponse")
            .field("viewer_id", &self.viewer_id)
            .field("native_window", &self.native_window)
            .field("transport_mode", &self.transport_mode)
            .field("route_tier", &self.route_tier)
            .finish_non_exhaustive()
    }
}

/// Response from `remote_desktop_unlock_status` (`ControllerLocal`).
///
/// The command and field names predate the switch they now report: "Allow
/// remote desktop control" of this device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopUnlockStatusResponse {
    /// Whether other devices may open this desktop at all (defaults to `false`).
    pub enabled: bool,
    /// Whether this OS can host a remote desktop.
    pub supported: bool,
    /// Whether the service Windows hosts every session with is ready. Other systems need none.
    pub helper_ready: bool,
    /// The installed Windows service runs an older desktop host than this version ships. It
    /// keeps working until the user confirms the update.
    pub update_available: bool,
    /// Machine-readable reason when `supported == false` or `helper_ready == false`.
    pub setup_reason: Option<String>,
    /// The signed-in OS account, whose password turns the switch on.
    pub username: String,
    /// Host OS identifier (`macos`, `windows`, `linux`).
    pub platform: String,
    /// Whether this device's screen is currently locked.
    pub screen_locked: bool,
}

/// Request for `remote_desktop_set_unlock` (`ControllerLocal`).
#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopSetUnlockRequest {
    pub enabled: bool,
    /// Login password of this device. Checked once when macOS or Linux turns the switch on
    /// and never stored. Windows asks an administrator instead and ignores it.
    pub password: Option<String>,
    /// Optional OS account username override (defaults to current OS user).
    pub username: Option<String>,
}

impl std::fmt::Debug for RemoteDesktopSetUnlockRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteDesktopSetUnlockRequest")
            .field("enabled", &self.enabled)
            .field(
                "has_password",
                &self.password.as_ref().is_some_and(|p| !p.is_empty()),
            )
            .field("username", &self.username)
            .finish()
    }
}

/// Request for `remote_desktop_local_viewer_close` (`ControllerLocal`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopLocalViewerCloseRequest {
    pub viewer_id: String,
}

/// Response from `remote_desktop_local_viewer_close`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteDesktopLocalViewerCloseResponse {
    pub closed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_indicator_distinguishes_viewing_from_control() {
        for view_only in [false, true] {
            let info = RemoteDesktopHostSessionInfo {
                view_only,
                ..Default::default()
            };
            let wire = serde_json::to_value(&info).unwrap();
            assert_eq!(wire["viewOnly"], view_only);
            assert_eq!(wire["transportMode"], "rustdesk_link");
            assert_eq!(
                serde_json::from_value::<RemoteDesktopHostSessionInfo>(wire).unwrap(),
                info
            );
        }
    }

    #[test]
    fn open_request_defaults_to_rustdesk_adaptive_and_accepts_explicit_limits() {
        let parsed: RemoteDesktopOpenRequest = serde_json::from_str("{}").unwrap();
        assert!(!parsed.host_viewer);
        assert!(!parsed.config.view_only);
        assert_eq!(parsed.config.max_width, 0);
        assert_eq!(parsed.config.max_height, 0);
        assert_eq!(parsed.config.target_fps, 0);
        assert_eq!(parsed.config.bitrate_kbps, 0);
        assert_eq!(parsed.config.codec, RemoteDesktopCodec::Hevc);
        assert_eq!(
            parsed.config.transport_mode,
            RemoteDesktopTransportMode::RustdeskLink
        );
        assert!(parsed.config.enable_clipboard);

        let limited: RemoteDesktopOpenRequest = serde_json::from_str(
            r#"{"config":{"maxWidth":1920,"maxHeight":1080,"targetFps":15,"bitrateKbps":4000}}"#,
        )
        .unwrap();
        assert_eq!(limited.config.max_width, 1920);
        assert_eq!(limited.config.max_height, 1080);
        assert_eq!(limited.config.target_fps, 15);
        assert_eq!(limited.config.bitrate_kbps, 4000);
    }

    #[test]
    fn rustdesk_is_the_only_transport() {
        let request = RemoteDesktopOpenRequest::default();
        let mut wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["config"]["transportMode"], "rustdesk_link");
        assert_eq!(
            serde_json::from_value::<RemoteDesktopOpenRequest>(wire.clone()).unwrap(),
            request
        );
        wire["config"]["transportMode"] = serde_json::json!("other");
        assert!(serde_json::from_value::<RemoteDesktopOpenRequest>(wire).is_err());

        let mut reply = serde_json::to_value(RemoteDesktopOpenResponse::default()).unwrap();
        reply["transportMode"] = serde_json::json!("other");
        assert!(serde_json::from_value::<RemoteDesktopOpenResponse>(reply.clone()).is_err());
        reply.as_object_mut().unwrap().remove("transportMode");
        assert!(serde_json::from_value::<RemoteDesktopOpenResponse>(reply).is_err());
    }

    #[test]
    fn lock_requires_an_explicit_capability_and_control() {
        let caps = RemoteDesktopCapabilities {
            supports_rustdesk_link: true,
            ..Default::default()
        };
        assert!(!caps.supports_lock_and_disconnect);
        assert!(!RemoteDesktopLocalViewerOpenResponse::default().supports_lock_and_disconnect);
        let cmd: RemoteDesktopControlRequest =
            serde_json::from_str(r#"{"sessionId":"a","control":{"action":"lock_and_disconnect"}}"#)
                .unwrap();
        assert_eq!(cmd.control, RemoteDesktopControlAction::LockAndDisconnect);
        assert_eq!(
            serde_json::to_value(cmd).unwrap()["control"]["action"],
            "lock_and_disconnect"
        );
    }

    #[test]
    fn stats_control_round_trip() {
        let stats_req = RemoteDesktopControlRequest {
            session_id: "rd-1".to_string(),
            control: RemoteDesktopControlAction::GetStats,
        };
        let stats_json = serde_json::to_string(&stats_req).unwrap();
        let stats_back: RemoteDesktopControlRequest = serde_json::from_str(&stats_json).unwrap();
        assert_eq!(stats_back, stats_req);
    }

    #[test]
    fn control_rpc_rejects_pairing_auto_unlock_and_separate_data_channels() {
        for action in [
            "submit_pair_pin",
            "unlock",
            "clipboard_cursor",
            "get_clipboard",
            "set_clipboard",
            "set_clipboard_sync",
            "file_transfer",
        ] {
            let control = serde_json::json!({ "action": action, "pin": "1234", "enabled": true });
            assert!(
                serde_json::from_value::<RemoteDesktopControlAction>(control).is_err(),
                "{action}"
            );
        }
    }

    #[test]
    fn rustdesk_link_round_trips_and_redacts_session_token() {
        let reply = RemoteDesktopOpenResponse {
            session_id: "rd-1".into(),
            transport_mode: RemoteDesktopTransportMode::RustdeskLink,
            rustdesk_port: Some(48011),
            rustdesk_token: Some("super-secret-rustdesk-pass".into()),
            codec: RemoteDesktopCodec::Vp9,
            ..Default::default()
        };
        let wire = serde_json::to_value(&reply).unwrap();
        assert_eq!(wire["transportMode"], "rustdesk_link");
        assert_eq!(wire["codec"], "vp9");
        assert_eq!(reply, serde_json::from_value(wire).unwrap());
        let dbg = format!("{reply:?}");
        assert!(!dbg.contains("super-secret-rustdesk-pass"));
        assert!(dbg.contains("has_rustdesk_token: true"));
    }

    #[test]
    fn sensitive_fields_are_redacted_in_debug() {
        let viewer = RemoteDesktopLocalViewerOpenResponse {
            viewer_url: "http://127.0.0.1:3000/#v2.private".into(),
            ..Default::default()
        };
        assert!(!format!("{viewer:?}").contains("private"));
        let req = RemoteDesktopSetUnlockRequest {
            enabled: true,
            password: Some("super-secret-pass".to_string()),
            username: Some("alice".to_string()),
        };
        let debug_str = format!("{req:?}");
        assert!(!debug_str.contains("super-secret-pass"));
        assert!(debug_str.contains("has_password: true"));

        let open_resp = RemoteDesktopOpenResponse {
            session_id: "rd-1".to_string(),
            host_viewer_path: Some("/#v2.private".into()),
            ..Default::default()
        };
        assert!(!format!("{open_resp:?}").contains("private"));
    }

    #[test]
    fn local_viewer_open_request_round_trips_optional_appearance() {
        let decoded: RemoteDesktopLocalViewerOpenRequest = serde_json::from_str(
            r#"{"targetDeviceId":"dev-1","targetDeviceName":"Studio","config":{}}"#,
        )
        .unwrap();
        assert_eq!(decoded.target_device_id, "dev-1");
        assert_eq!(decoded.theme, None);
        assert_eq!(decoded.locale, None);
        assert_eq!(decoded.window_title, None);

        let request = RemoteDesktopLocalViewerOpenRequest {
            target_device_id: "dev-2".to_string(),
            target_device_name: "Mini".to_string(),
            config: RemoteDesktopSessionConfig::default(),
            theme: Some("dark".to_string()),
            locale: Some("zh-CN".to_string()),
            window_title: Some("Mini · 远程桌面".to_string()),
        };
        let wire = serde_json::to_string(&request).unwrap();
        let round_tripped: RemoteDesktopLocalViewerOpenRequest =
            serde_json::from_str(&wire).unwrap();
        assert_eq!(round_tripped.theme.as_deref(), Some("dark"));
        assert_eq!(round_tripped.locale.as_deref(), Some("zh-CN"));
        assert_eq!(
            round_tripped.window_title.as_deref(),
            Some("Mini · 远程桌面")
        );
    }
}
