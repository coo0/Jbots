//! Virtual Link port slots and Link route classification for Remote Desktop.

use openbitfun_link::MeshRoute;
use openbitfun_product_domains::remote_desktop::RemoteDesktopRouteTier;

/// RustDesk host slots for native KCP/UDP and Web Viewer TCP tunnels.
pub(crate) const STREAM_SLOTS: [u16; 5] = [48011, 48051, 48091, 48131, 48171];

/// Only registered remote-desktop viewer/session ports may be dialed by `ViewerTunnel`.
pub fn is_viewer_port(port: u16) -> bool {
    STREAM_SLOTS.contains(&port)
}

/// Converts an `openbitfun-link` [`MeshRoute`] into the product domain's route tier.
pub fn route_tier_from_mesh(route: Option<&MeshRoute>) -> RemoteDesktopRouteTier {
    match route {
        Some(MeshRoute::DirectLan) => RemoteDesktopRouteTier::DirectLan,
        Some(MeshRoute::DirectIpv4) | Some(MeshRoute::DirectIpv6) => {
            RemoteDesktopRouteTier::DirectWan
        }
        Some(MeshRoute::RelayedPeer) => RemoteDesktopRouteTier::RelayedPeer,
        Some(MeshRoute::RelayedServer) => RemoteDesktopRouteTier::RelayedServer,
        None => RemoteDesktopRouteTier::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbitfun_link::{MESH_REMOTE_DESKTOP_PORT_FIRST, MESH_REMOTE_DESKTOP_PORT_LAST};

    #[test]
    fn only_rustdesk_host_slots_are_viewer_endpoints() {
        for &slot in &STREAM_SLOTS {
            assert!(
                (MESH_REMOTE_DESKTOP_PORT_FIRST..=MESH_REMOTE_DESKTOP_PORT_LAST).contains(&slot)
            );
            assert!(is_viewer_port(slot));
        }
        for port in [22, 80, 47991, 48031, 48071, 48111, 48151] {
            assert!(!is_viewer_port(port));
        }
    }
}
