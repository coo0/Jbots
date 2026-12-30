//! Virtual UDP sockets through the Link node's userspace stack.
//!
//! Native RustDesk sessions carry KCP datagrams over [`LinkUdpSocket`] to avoid
//! adding userspace TCP head-of-line blocking on lossy paths.

use std::net::SocketAddr;

use easytier_core::gateway::DataPlaneUdpSocket;

/// Maximum media datagram payload recommended over Link virtual UDP to avoid
/// outer IP fragmentation after EasyTier tunnel and encryption overhead.
pub const LINK_UDP_SAFE_PAYLOAD_BYTES: usize = 1180;

/// First virtual port for remote desktop tunnels (native KCP/UDP and Web Viewer TCP).
pub const MESH_REMOTE_DESKTOP_PORT_FIRST: u16 = 47984;
/// Last virtual port for remote desktop tunnels (inclusive).
pub const MESH_REMOTE_DESKTOP_PORT_LAST: u16 = 48175;

/// A virtual UDP socket bound to this node's EasyTier virtual address.
pub struct LinkUdpSocket {
    inner: DataPlaneUdpSocket,
}

impl std::fmt::Debug for LinkUdpSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkUdpSocket")
            .field("local_addr", &self.inner.local_addr())
            .finish()
    }
}

impl LinkUdpSocket {
    pub(crate) fn new(inner: DataPlaneUdpSocket) -> Self {
        Self { inner }
    }

    /// This socket's virtual address (`<virtual_ipv4>:<port>`).
    pub fn local_addr(&self) -> SocketAddr {
        self.inner.local_addr()
    }

    /// Sends one virtual UDP datagram to `addr`.
    pub async fn send_to(&self, buf: &[u8], addr: SocketAddr) -> std::io::Result<usize> {
        self.inner.send_to(buf, addr).await
    }

    /// Receives one virtual UDP datagram, returning `(bytes_read, sender_addr)`.
    pub async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
        self.inner.recv_from(buf).await
    }
}
