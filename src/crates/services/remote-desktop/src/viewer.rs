//! Controller-side viewer session manager for native Desktop.
//!
//! The native RustDesk client connects over a Link UDP tunnel using KCP.
//! When the native client is unavailable, a Link TCP tunnel connects to the
//! RustDesk Web Viewer on the host.

use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use openbitfun_link::Link;
use openbitfun_product_domains::remote_desktop::{
    RemoteDesktopCodec, RemoteDesktopOpenResponse, RemoteDesktopSessionConfig,
};
use openbitfun_services_core::process_manager::create_tokio_command;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{ChildStderr, ChildStdin};
use tokio::sync::{oneshot, Mutex};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::binaries::find_rustdesk_client;
use crate::viewer_tunnel::{ViewerTunnel, ViewerUdpTunnel};

/// Callback invoked when a native RustDesk viewer window exits on its own (e.g. user closed the OS window).
/// Arguments: `(viewer_id, session_id, target_device_id)`.
pub type ViewerExitCallback = Arc<dyn Fn(String, String, String) + Send + Sync>;

/// Result of opening a local desktop viewer tunnel or native `openbitfun-rd` window.
#[derive(Debug, Clone)]
pub struct OpenedViewer {
    pub viewer_id: String,
    pub viewer_url: String,
    pub native_window: bool,
}

enum ActiveViewer {
    /// Native `openbitfun-rd` Flutter desktop window supervised by a background exit-watcher task.
    Native {
        session_id: String,
        target_device_id: String,
        stdin: Option<ChildStdin>,
        close_tx: Option<oneshot::Sender<()>>,
        watcher: Option<JoinHandle<()>>,
    },
    /// Direct Link tunnel to the host's in-process RustDesk Web Viewer.
    Loopback {
        session_id: String,
        target_device_id: String,
        tunnel: Option<ViewerTunnel>,
    },
}

impl ActiveViewer {
    fn target_info(&self) -> (String, String) {
        match self {
            Self::Native {
                session_id,
                target_device_id,
                ..
            }
            | Self::Loopback {
                session_id,
                target_device_id,
                ..
            } => (session_id.clone(), target_device_id.clone()),
        }
    }

    async fn shutdown(self) {
        match self {
            Self::Native {
                mut stdin,
                mut close_tx,
                mut watcher,
                ..
            } => {
                // Closing stdin triggers `OPENBITFUN_RUSTDESK_WATCH_STDIN=1` graceful exit.
                drop(stdin.take());
                if let Some(tx) = close_tx.take() {
                    let _ = tx.send(());
                }
                if let Some(handle) = watcher.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
                }
            }
            Self::Loopback { mut tunnel, .. } => {
                if let Some(mut tunnel) = tunnel.take() {
                    tunnel.shutdown().await;
                }
            }
        }
    }
}

/// Manages active controller-side viewer tunnels and native `openbitfun-rd` processes.
#[derive(Default)]
pub struct RemoteDesktopViewerManager {
    viewers: Arc<Mutex<HashMap<String, ActiveViewer>>>,
    targets: Arc<StdMutex<HashMap<String, (String, String)>>>, // viewer_id -> (session_id, target_device_id)
    on_exit: StdMutex<Option<ViewerExitCallback>>,
}

impl RemoteDesktopViewerManager {
    /// Registers a callback invoked when a native `openbitfun-rd` window closes on its own.
    pub fn set_exit_callback(&self, cb: ViewerExitCallback) {
        if let Ok(mut guard) = self.on_exit.lock() {
            *guard = Some(cb);
        }
    }

    /// Opens a controller viewer (native `openbitfun-rd` Flutter window when staged, otherwise
    /// host-rendered Web Viewer tunnel) for an already-opened host session.
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        &self,
        link: Option<Arc<Link>>,
        target_device_id: String,
        target_device_name: &str,
        opened: &RemoteDesktopOpenResponse,
        config: &RemoteDesktopSessionConfig,
        theme: Option<&str>,
        locale: Option<&str>,
        window_title: Option<&str>,
    ) -> Result<OpenedViewer, String> {
        // Case 1 (Primary Desktop path): Native `openbitfun-rd` Flutter desktop client window.
        if let (Some(remote_rd_port), Some(rd_password)) =
            (opened.rustdesk_port, opened.rustdesk_token.as_ref())
        {
            let client_bin = find_rustdesk_client().ok_or_else(|| {
                "rustdesk_not_installed: native openbitfun-rd client is not installed on this controller"
                    .to_string()
            })?;

            let (tunnel, local_rd_port) = if let Some(link) = link {
                let t =
                    ViewerUdpTunnel::open(link, target_device_id.clone(), remote_rd_port).await?;
                let p = t.port();
                (Some(t), p)
            } else {
                (None, remote_rd_port)
            };

            let title = resolve_window_title(target_device_name, locale, window_title);
            let peer_key = stable_peer_key(&target_device_id);
            let mut cmd = create_tokio_command(&client_bin.executable);
            cmd.arg("--openbitfun-session")
                .current_dir(&client_bin.work_dir)
                .env("OPENBITFUN_RUSTDESK_SESSION", "1")
                .env("OPENBITFUN_RUSTDESK_WATCH_STDIN", "1")
                .env("OPENBITFUN_RUSTDESK_CONNECT", &peer_key)
                .env(
                    "OPENBITFUN_RUSTDESK_KCP_ADDR",
                    format!("127.0.0.1:{local_rd_port}"),
                )
                .env("OPENBITFUN_RUSTDESK_PASSWORD", rd_password)
                .env("OPENBITFUN_RUSTDESK_TITLE", &title)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            if let Some(t) = theme.map(str::trim).filter(|s| !s.is_empty()) {
                cmd.env("OPENBITFUN_RUSTDESK_THEME", t);
            }
            if let Some(l) = locale.map(str::trim).filter(|s| !s.is_empty()) {
                cmd.env("OPENBITFUN_RUSTDESK_LANG", l);
            }
            if config.view_only {
                cmd.env("OPENBITFUN_RUSTDESK_VIEW_ONLY", "1");
            }
            cmd.envs(explicit_quality_env(config));
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    log::error!(
                        "Failed to spawn native RustDesk viewer ({}): {}",
                        client_bin.executable.display(),
                        e
                    );
                    if let Some(mut t) = tunnel {
                        t.shutdown().await;
                    }
                    return Err(format!("rustdesk_viewer_spawn_failed: {e}"));
                }
            };
            let stdin = child.stdin.take();
            let stderr_tail = spawn_stderr_collector(child.stderr.take(), "viewer-native");

            // Brief startup sanity check so an immediate crash surfaces loudly as an error.
            tokio::time::sleep(Duration::from_millis(150)).await;
            if let Ok(Some(status)) = child.try_wait() {
                drop(stdin);
                tokio::time::sleep(Duration::from_millis(50)).await;
                let detail = format_stderr_tail(&stderr_tail);
                log::error!(
                    "Native RustDesk viewer ({}) exited before ready: status={} stderr={}",
                    client_bin.executable.display(),
                    status,
                    if detail.is_empty() {
                        "<empty>"
                    } else {
                        &detail
                    }
                );
                if let Some(mut t) = tunnel {
                    t.shutdown().await;
                }
                let suffix = if detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({detail})")
                };
                return Err(format!(
                    "rustdesk_viewer_exited_before_ready: status={status}{suffix}"
                ));
            }

            let viewer_id = format!("rdv-{}", Uuid::new_v4().simple());
            let session_id = opened.session_id.clone();
            let (close_tx, close_rx) = oneshot::channel::<()>();

            let viewers_bg = Arc::clone(&self.viewers);
            let targets_bg = Arc::clone(&self.targets);
            let on_exit = self.on_exit.lock().ok().and_then(|g| g.clone());
            let vid_bg = viewer_id.clone();
            let sid_bg = session_id.clone();
            let tid_bg = target_device_id.clone();

            let watcher = tokio::spawn(async move {
                let mut tunnel = tunnel;
                let exited_by_user = tokio::select! {
                    biased;
                    _ = close_rx => {
                        let exited = tokio::time::timeout(
                            Duration::from_millis(1500),
                            child.wait(),
                        )
                        .await;
                        if exited.is_err() {
                            let _ = child.kill().await;
                            let _ = child.wait().await;
                        }
                        false
                    }
                    _ = child.wait() => true,
                };
                if let Some(mut t) = tunnel.take() {
                    t.shutdown().await;
                }
                if exited_by_user {
                    if let Ok(mut map) = targets_bg.lock() {
                        map.remove(&vid_bg);
                    }
                    let _ = viewers_bg.lock().await.remove(&vid_bg);
                    if let Some(cb) = on_exit {
                        cb(vid_bg, sid_bg, tid_bg);
                    }
                }
            });

            self.register(
                viewer_id.clone(),
                ActiveViewer::Native {
                    session_id,
                    target_device_id,
                    stdin,
                    close_tx: Some(close_tx),
                    watcher: Some(watcher),
                },
            )
            .await;

            return Ok(OpenedViewer {
                viewer_id,
                viewer_url: String::new(),
                native_window: true,
            });
        }

        // Case 2: Host-rendered RustDesk Web Viewer (direct Link HTTP/WS tunnel).
        let remote_viewer_port = opened.host_viewer_port.ok_or("unsupported_protocol")?;
        let path = opened
            .host_viewer_path
            .as_deref()
            .filter(|path| valid_viewer_path(path))
            .ok_or("unsupported_protocol")?;

        let (tunnel, local_port) = if let Some(link) = link {
            let t = ViewerTunnel::open(link, target_device_id.clone(), remote_viewer_port).await?;
            let p = t.port();
            (Some(t), p)
        } else {
            (None, remote_viewer_port)
        };

        let viewer_id = format!("rdv-{}", Uuid::new_v4().simple());
        let viewer_url = format!("http://127.0.0.1:{local_port}{path}");
        self.register(
            viewer_id.clone(),
            ActiveViewer::Loopback {
                session_id: opened.session_id.clone(),
                target_device_id,
                tunnel,
            },
        )
        .await;
        Ok(OpenedViewer {
            viewer_id,
            viewer_url,
            native_window: false,
        })
    }

    async fn register(&self, viewer_id: String, viewer: ActiveViewer) {
        let info = viewer.target_info();
        if let Ok(mut map) = self.targets.lock() {
            map.insert(viewer_id.clone(), info);
        }
        self.viewers.lock().await.insert(viewer_id, viewer);
    }

    pub fn session_target(&self, viewer_id: &str) -> Option<(String, String)> {
        self.targets
            .lock()
            .ok()
            .and_then(|map| map.get(viewer_id).cloned())
    }

    pub async fn close(&self, viewer_id: &str) -> bool {
        if let Ok(mut map) = self.targets.lock() {
            map.remove(viewer_id);
        }
        let removed = self.viewers.lock().await.remove(viewer_id);
        if let Some(viewer) = removed {
            viewer.shutdown().await;
            true
        } else {
            false
        }
    }

    pub async fn close_all(&self) {
        if let Ok(mut map) = self.targets.lock() {
            map.clear();
        }
        let list: Vec<ActiveViewer> = self.viewers.lock().await.drain().map(|(_, v)| v).collect();
        for viewer in list {
            viewer.shutdown().await;
        }
    }
}

/// Keep the one-time credential in the RustDesk Web Viewer URL fragment.
fn valid_viewer_path(path: &str) -> bool {
    path.strip_prefix("/#v2.")
        .is_some_and(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Stable, deterministic `domain:port` peer identifier derived from `target_device_id`.
///
/// Must satisfy RustDesk's `is_direct_ip_access` (`is_domain_port_str`) check so:
/// 1. The client treats our Link-encrypted KCP tunnel as direct access (no spurious
///    "Insecure Connection" confirmation dialog).
/// 2. The controlled host accepts `LoginRequest.username` without requiring a
///    rendezvous-assigned numeric ID (avoiding `Offline` login rejection).
/// 3. RustDesk's `PeerConfig` (which safely base64-encodes `:` in filenames on all OSes)
///    persists per-device quality, FPS, codec, and view-style preferences across sessions.
///
/// No DNS resolution occurs because `OPENBITFUN_RUSTDESK_KCP_ADDR` bypasses name lookup.
fn stable_peer_key(target_device_id: &str) -> String {
    let mut label: String = target_device_id
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(56)
        .collect();
    while label.ends_with('-') {
        label.pop();
    }
    let label = label.trim_start_matches('-');
    if label.is_empty() {
        "local.obf.internal:21118".to_string()
    } else {
        format!("d-{label}.obf.internal:21118")
    }
}

fn resolve_window_title(
    target_device_name: &str,
    locale: Option<&str>,
    explicit_title: Option<&str>,
) -> String {
    if let Some(title) = explicit_title.map(str::trim).filter(|s| !s.is_empty()) {
        return title.to_string();
    }
    let suffix = match locale.map(|l| l.trim().to_ascii_lowercase().replace('_', "-")) {
        Some(l)
            if l == "tw"
                || l.starts_with("zh-tw")
                || l.starts_with("zh-hk")
                || l.starts_with("zh-mo")
                || l.contains("hant") =>
        {
            "遠端桌面"
        }
        Some(l) if l == "zh" || l == "cn" || l.starts_with("zh-") => "远程桌面",
        _ => "Remote Desktop",
    };
    let clean = target_device_name.trim();
    if clean.is_empty() {
        suffix.to_string()
    } else {
        format!("{clean} · {suffix}")
    }
}

fn spawn_stderr_collector(
    stderr: Option<ChildStderr>,
    role: &'static str,
) -> Arc<StdMutex<VecDeque<String>>> {
    let tail: Arc<StdMutex<VecDeque<String>>> =
        Arc::new(StdMutex::new(VecDeque::with_capacity(16)));
    let Some(stderr) = stderr else {
        return tail;
    };
    let tail_bg = Arc::clone(&tail);
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let clipped: String = trimmed.chars().take(240).collect();
            log::warn!("openbitfun-rd {role} stderr: {clipped}");
            if let Ok(mut buf) = tail_bg.lock() {
                if buf.len() >= 12 {
                    buf.pop_front();
                }
                buf.push_back(clipped);
            }
        }
    });
    tail
}

fn format_stderr_tail(tail: &Arc<StdMutex<VecDeque<String>>>) -> String {
    let Ok(guard) = tail.lock() else {
        return String::new();
    };
    let joined = guard.iter().cloned().collect::<Vec<_>>().join(" | ");
    joined.chars().take(400).collect()
}

/// Environment for the quality settings the user picked in OpenBitFun. Everything left on
/// automatic is omitted, so the client keeps its own defaults and per-device preferences.
fn explicit_quality_env(config: &RemoteDesktopSessionConfig) -> Vec<(&'static str, String)> {
    let mut env = Vec::new();
    if config.target_fps > 0 {
        env.push((
            "OPENBITFUN_RUSTDESK_FPS",
            config.target_fps.clamp(5, 120).to_string(),
        ));
    }
    // RustDesk has presets instead of a bitrate; same mapping as its Web Viewer bridge.
    let image_quality = match config.bitrate_kbps {
        0 => None,
        1..=2500 => Some("low"),
        15000.. => Some("best"),
        _ => Some("balanced"),
    };
    if let Some(image_quality) = image_quality {
        env.push((
            "OPENBITFUN_RUSTDESK_IMAGE_QUALITY",
            image_quality.to_string(),
        ));
    }
    // The UI sends HEVC for "automatic", which is what the client already prefers.
    if !matches!(
        config.codec,
        RemoteDesktopCodec::Hevc | RemoteDesktopCodec::Jpeg
    ) {
        env.push((
            "OPENBITFUN_RUSTDESK_CODEC",
            config.codec.as_str().to_string(),
        ));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::{explicit_quality_env, resolve_window_title, stable_peer_key, valid_viewer_path};
    use openbitfun_product_domains::remote_desktop::{
        RemoteDesktopCodec, RemoteDesktopSessionConfig,
    };

    #[test]
    fn web_viewer_requires_a_rustdesk_session_fragment() {
        let token = "ab".repeat(32);
        assert!(valid_viewer_path(&format!("/#v2.{token}")));
        for path in [
            format!("/#{token}"),
            format!("/?token={token}"),
            format!("/#v2.{token}0"),
            format!("/#v2.{}", "x".repeat(64)),
        ] {
            assert!(!valid_viewer_path(&path));
        }
    }

    #[test]
    fn only_explicit_quality_settings_reach_the_native_client() {
        let env = |target_fps, bitrate_kbps, codec| {
            explicit_quality_env(&RemoteDesktopSessionConfig {
                target_fps,
                bitrate_kbps,
                codec,
                ..Default::default()
            })
        };
        assert!(env(0, 0, RemoteDesktopCodec::Hevc).is_empty());
        assert_eq!(
            env(60, 30000, RemoteDesktopCodec::Av1),
            [
                ("OPENBITFUN_RUSTDESK_FPS", "60".to_string()),
                ("OPENBITFUN_RUSTDESK_IMAGE_QUALITY", "best".to_string()),
                ("OPENBITFUN_RUSTDESK_CODEC", "av1".to_string()),
            ]
        );
        for (kbps, quality) in [(2000, "low"), (4000, "balanced"), (15000, "best")] {
            assert_eq!(
                env(0, kbps, RemoteDesktopCodec::Hevc),
                [("OPENBITFUN_RUSTDESK_IMAGE_QUALITY", quality.to_string())]
            );
        }
        assert_eq!(env(500, 0, RemoteDesktopCodec::Hevc)[0].1, "120");
    }

    #[test]
    fn stable_peer_key_matches_rustdesk_direct_domain_port_contract() {
        assert_eq!(
            stable_peer_key("d532fc61a2f412546e6a70815fecb2ce"),
            "d-d532fc61a2f412546e6a70815fecb2ce.obf.internal:21118"
        );
        assert_eq!(
            stable_peer_key("dev_abc-123"),
            "d-dev-abc-123.obf.internal:21118"
        );
        assert_eq!(
            stable_peer_key("127.0.0.1:48011"),
            "d-127-0-0-1-48011.obf.internal:21118"
        );
        assert_eq!(stable_peer_key("   "), "local.obf.internal:21118");
        assert_eq!(stable_peer_key("___"), "local.obf.internal:21118");
        assert_eq!(stable_peer_key("a"), "d-a.obf.internal:21118");

        // Every generated key must be an RFC-1123 `<labels>.<alpha-tld>:<port>` string
        // so RustDesk's `is_direct_ip_access` returns true on both client and host.
        for sample in [
            "d532fc61a2f412546e6a70815fecb2ce",
            "dev_abc-123",
            "127.0.0.1:48011",
            "___",
            "a",
            &"x".repeat(80),
        ] {
            let key = stable_peer_key(sample);
            let (host, port) = key.rsplit_once(':').expect("must include :port");
            assert!(port.parse::<u16>().is_ok(), "invalid port in {key}");
            let labels: Vec<&str> = host.split('.').collect();
            assert!(labels.len() >= 2, "must have multiple labels: {key}");
            for label in &labels {
                assert!((1..=63).contains(&label.len()), "bad label len: {key}");
                assert!(
                    label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                    "invalid label char in {key}"
                );
                assert!(
                    !label.starts_with('-') && !label.ends_with('-'),
                    "leading/trailing hyphen in {key}"
                );
            }
            let tld = labels.last().unwrap();
            assert!(tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_lowercase()));
        }
    }

    #[test]
    fn resolve_window_title_prefers_explicit_and_falls_back_by_locale() {
        assert_eq!(
            resolve_window_title("MacMini", Some("en-US"), Some("MacMini · Custom")),
            "MacMini · Custom"
        );
        assert_eq!(
            resolve_window_title("MacMini", Some("zh-CN"), None),
            "MacMini · 远程桌面"
        );
        assert_eq!(
            resolve_window_title("MacMini", Some("zh-TW"), None),
            "MacMini · 遠端桌面"
        );
        assert_eq!(
            resolve_window_title("MacMini", Some("en-US"), None),
            "MacMini · Remote Desktop"
        );
        assert_eq!(resolve_window_title("", Some("zh-CN"), None), "远程桌面");
        assert_eq!(resolve_window_title("", None, None), "Remote Desktop");
    }
}
