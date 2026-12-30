//! Thin pure-Rust loopback TCP -> OpenBitFun Link virtual TCP tunnel for mobile
//! Remote Desktop controllers (shared across iOS, Android, and HarmonyOS).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use openbitfun_link::session::Link;
use openbitfun_remote_desktop::viewer_tunnel::ViewerTunnel;
use tokio::sync::watch;

struct ActiveTunnel {
    _viewer: ViewerTunnel,
}

/// Manages active loopback -> Link TCP tunnels for the mobile controller.
pub(crate) struct TcpTunnelRegistry {
    tunnels: Mutex<HashMap<u32, ActiveTunnel>>,
    next_id: AtomicU32,
    account: watch::Sender<()>,
}

impl Default for TcpTunnelRegistry {
    fn default() -> Self {
        Self {
            tunnels: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            account: watch::channel(()).0,
        }
    }
}

impl TcpTunnelRegistry {
    /// Capture before checking account credentials. Signing out or switching
    /// accounts invalidates pending opens.
    pub(crate) fn account(&self) -> watch::Receiver<()> {
        self.account.subscribe()
    }

    /// Opens a loopback TCP listener on `127.0.0.1:0` forwarding to `(target_device_id, remote_port)`
    /// over OpenBitFun Link. Returns `(tunnel_id, local_port)`.
    pub(crate) async fn open(
        &self,
        link: Arc<Link>,
        target_device_id: String,
        remote_port: u16,
        account: watch::Receiver<()>,
    ) -> Result<(u32, u16), String> {
        let viewer = ViewerTunnel::open(link, target_device_id, remote_port).await?;
        let local_port = viewer.port();

        let tunnel_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self
            .tunnels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if account.has_changed().unwrap_or(true) {
            return Err("session_closed".into());
        }
        guard.insert(tunnel_id, ActiveTunnel { _viewer: viewer });
        Ok((tunnel_id, local_port))
    }

    pub(crate) fn close(&self, tunnel_id: u32) {
        let removed = self
            .tunnels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&tunnel_id);
        drop(removed);
    }

    pub(crate) fn close_all(&self) {
        let mut active = self
            .tunnels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.account.send_replace(());
        let drained = std::mem::take(&mut *active);
        drop(active);
        drop(drained);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_change_invalidates_pending_tunnels() {
        let registry = TcpTunnelRegistry::default();
        let opening = registry.account();
        registry.close(1);
        assert!(!opening.has_changed().unwrap());
        registry.close_all();
        assert!(opening.has_changed().unwrap());
        assert!(!registry.account().has_changed().unwrap());
    }

    #[test]
    fn accepts_only_rustdesk_viewer_ports_on_valid_devices() {
        let valid_id = "0123456789abcdef0123456789abcdef";
        for port in [48011, 48051, 48091, 48131, 48171] {
            assert!(ViewerTunnel::validate_target(valid_id, port).is_ok());
        }
        for port in [22, 80, 47990, 47991, 48012, 48031, 50000] {
            assert!(ViewerTunnel::validate_target(valid_id, port).is_err());
        }
        assert!(ViewerTunnel::validate_target("bad id!", 48011).is_err());
    }
}
