use super::DesktopDirectory;
use openbitfun_obp::fleet::host::{FleetPresenceSource, LinkPresence};
use openbitfun_obp::fleet::sync::FleetPeerPresence;
use openbitfun_obp::fleet::FleetFuture;
use std::sync::Arc;

/// Link normally promotes peers even without directory rows. On a NAS a route
/// is not consent: constrain the merged peers, not just the directory input.
pub(super) struct NasPresence {
    pub(super) inner: Arc<LinkPresence>,
    pub(super) directory: Arc<DesktopDirectory>,
    pub(super) scope: crate::api::account_directory::NasScope,
}

impl FleetPresenceSource for NasPresence {
    fn presence(&self) -> FleetFuture<'_, Vec<FleetPeerPresence>> {
        Box::pin(async move { self.presence_snapshot().await.0 })
    }

    fn presence_snapshot(&self) -> FleetFuture<'_, (Vec<FleetPeerPresence>, bool)> {
        Box::pin(async move {
            let (mut peers, authoritative) = self.inner.presence_snapshot().await;
            if !self.scope.is_current() || self.scope.is_retired() {
                return (Vec::new(), false);
            }
            if let Some(targets) = &self.directory.nas_targets {
                let targets = targets.read().unwrap_or_else(|p| p.into_inner());
                peers.retain(|peer| {
                    peer.mesh
                        && peer.online
                        && targets.contains(&peer.device_id)
                        && crate::mesh::peer_authorized(&peer.device_id)
                });
            }
            (peers, authoritative)
        })
    }

    fn self_display_name(&self) -> Option<String> {
        self.inner.self_display_name()
    }

    fn invalidate_directory(&self) {
        self.inner.invalidate_directory();
    }
}
