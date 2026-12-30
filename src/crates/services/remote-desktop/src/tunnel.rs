//! Host-side Link virtual TCP and UDP forwarders to local `127.0.0.1` ports.
//!
//! Zero framing or codec inspection:
//! - [`HostViewerUdpTunnel`]: forwards native desktop RustDesk KCP-over-UDP datagrams
//!   over [`openbitfun_link::LinkUdpSocket`] so WAN packet loss is recovered by RustDesk's
//!   native KCP + EasyTier UDP FEC without userspace-TCP head-of-line blocking.
//! - [`HostViewerTcpTunnel`]: forwards the host Web Viewer HTTP+WS TCP stream (used by
//!   phones and desktops without the native client) untouched over OpenBitFun Link.

use std::collections::HashMap;
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openbitfun_link::{enlarge_udp_buffers, Link};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::watch;
use tokio::task::JoinHandle;

const BIND_TIMEOUT: Duration = Duration::from_secs(8);
const UDP_BUF_SIZE: usize = 2048;
const MAX_UDP_PEERS: usize = 16;
const UDP_PEER_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const UDP_REAP_INTERVAL: Duration = Duration::from_secs(15);

// The viewer may spend 12s detecting a lost stream and 24s redialing it.
// This deadline applies only while there are no TCP streams, including at startup.
const VIEWER_CONNECT_GRACE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewerState {
    Waiting,
    Attached,
    Detached,
    Retired,
}

/// Exposes one loopback TCP port on the controlled host over an OpenBitFun Link virtual TCP port.
pub struct HostViewerTcpTunnel {
    target: watch::Sender<u16>,
    #[cfg(feature = "host")]
    state: watch::Sender<ViewerState>,
    task: Option<JoinHandle<()>>,
}

trait ViewerListener: Send + 'static {
    type Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static;
    fn accept(&mut self) -> impl Future<Output = std::io::Result<Self::Stream>> + Send;
}

impl ViewerListener for openbitfun_link::LinkListener {
    type Stream = openbitfun_link::LinkStream;
    async fn accept(&mut self) -> std::io::Result<Self::Stream> {
        openbitfun_link::LinkListener::accept(self).await
    }
}

// All HTTP requests and the streaming WebSocket belong to the same viewer.
// Wait for the last forwarder, not the first completed asset request.
async fn forward_viewer(
    mut listener: impl ViewerListener,
    target: watch::Receiver<u16>,
    grace: Duration,
    activity: watch::Sender<ViewerState>,
    mut state_rx: watch::Receiver<ViewerState>,
) {
    let mut streams = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            biased;
            _ = state_rx.wait_for(|s| *s == ViewerState::Retired) => break,
            Some(_) = streams.join_next(), if !streams.is_empty() => {
                if streams.is_empty() {
                    activity.send_replace(ViewerState::Detached);
                }
                continue;
            }
            res = listener.accept() => res,
            _ = tokio::time::sleep(grace), if streams.is_empty() => break,
        };
        let mut link_stream = match accepted {
            Ok(stream) => stream,
            Err(err) => {
                log::debug!(
                    "Host RustDesk Link TCP accept ended: port={}, error={err}",
                    *target.borrow()
                );
                break;
            }
        };
        // Serialize acceptance with a new session replacing a detached one.
        if !activity.send_if_modified(|s| {
            if *s == ViewerState::Retired {
                return false;
            }
            *s = ViewerState::Attached;
            true
        }) {
            break;
        }
        let local_target_port = *target.borrow();
        streams.spawn(async move {
            match TcpStream::connect((Ipv4Addr::LOCALHOST, local_target_port)).await {
                Ok(mut local) => {
                    let _ = local.set_nodelay(true);
                    let _ = tokio::io::copy_bidirectional_with_sizes(
                        &mut link_stream,
                        &mut local,
                        16 * 1024,
                        64 * 1024,
                    )
                    .await;
                }
                Err(err) => {
                    log::debug!(
                        "Host RustDesk TCP connect 127.0.0.1:{local_target_port} failed: {err}"
                    );
                }
            }
        });
    }
}

impl HostViewerTcpTunnel {
    pub async fn start(
        link: Arc<Link>,
        virtual_port: u16,
        local_target_port: u16,
    ) -> Result<Self, String> {
        let listener = link.bind_tcp(virtual_port, BIND_TIMEOUT).await?;
        Ok(Self::forward(
            listener,
            local_target_port,
            VIEWER_CONNECT_GRACE,
        ))
    }

    fn forward(listener: impl ViewerListener, local_target_port: u16, grace: Duration) -> Self {
        let (state, rx) = watch::channel(ViewerState::Waiting);
        let (target, target_rx) = watch::channel(local_target_port);
        let task = tokio::spawn(forward_viewer(
            listener,
            target_rx,
            grace,
            state.clone(),
            rx,
        ));
        Self {
            target,
            #[cfg(feature = "host")]
            state,
            task: Some(task),
        }
    }

    #[cfg(feature = "host")]
    pub(crate) fn retire_if_detached(&self) -> bool {
        self.state.send_if_modified(|s| {
            if *s != ViewerState::Detached {
                return false;
            }
            *s = ViewerState::Retired;
            true
        })
    }

    #[cfg(feature = "host")]
    pub(crate) fn closed(&self) -> impl Future<Output = ()> + Send + 'static {
        let state = self.state.clone();
        async move { state.closed().await }
    }

    pub fn local_target_port(&self) -> u16 {
        *self.target.borrow()
    }

    /// Changes the local port when another host process takes over the session.
    #[cfg(feature = "host")]
    pub(crate) fn target(&self) -> watch::Sender<u16> {
        self.target.clone()
    }

    pub async fn shutdown(mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
            let _ = t.await;
        }
    }
}

impl Drop for HostViewerTcpTunnel {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

struct PeerUdpRelay {
    local_udp: Arc<UdpSocket>,
    last_seen_ms: Arc<AtomicU64>,
    reply_task: JoinHandle<()>,
}

impl Drop for PeerUdpRelay {
    fn drop(&mut self) {
        self.reply_task.abort();
    }
}

/// Windows WinSock delivers `WSAECONNRESET` (10054) to UDP `recv`/`recv_from`
/// whenever a previous datagram hit a closed loopback peer (e.g. after closing a
/// file-transfer sub-window). Treat transient datagram errors as non-fatal so the
/// tunnel keeps serving active flows.
pub(crate) fn is_transient_udp_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
    )
}

pub(crate) trait ViewerSocket: Send + Sync + 'static {
    fn recv_from(
        &self,
        buf: &mut [u8],
    ) -> impl Future<Output = std::io::Result<(usize, SocketAddr)>> + Send;
    fn send_to(
        &self,
        buf: &[u8],
        to: SocketAddr,
    ) -> impl Future<Output = std::io::Result<usize>> + Send;
}

impl ViewerSocket for openbitfun_link::LinkUdpSocket {
    async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
        openbitfun_link::LinkUdpSocket::recv_from(self, buf).await
    }

    async fn send_to(&self, buf: &[u8], to: SocketAddr) -> std::io::Result<usize> {
        openbitfun_link::LinkUdpSocket::send_to(self, buf, to).await
    }
}

/// Bound local queueing only. A full smoltcp socket wakes just the latest
/// sender, so a stalled send could block all later packets on this flow.
/// Treat a timeout as packet loss and let KCP handle retransmission.
pub(crate) async fn send_link_datagram(
    socket: &impl ViewerSocket,
    buf: &[u8],
    to: SocketAddr,
) -> std::io::Result<usize> {
    tokio::time::timeout(Duration::from_millis(50), socket.send_to(buf, to)).await?
}

/// Exposes one loopback UDP port on the controlled host (RustDesk native KCP) over an
/// OpenBitFun Link virtual UDP port (`LinkUdpSocket`), isolating each controller virtual
/// UDP flow onto its own loopback socket so concurrent desktop + file-transfer KCP streams
/// never collide.
pub struct HostViewerUdpTunnel {
    target: watch::Sender<u16>,
    shutdown_tx: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl HostViewerUdpTunnel {
    pub async fn start(
        link: Arc<Link>,
        virtual_port: u16,
        local_target_port: u16,
    ) -> Result<Self, String> {
        let link_udp = link.bind_udp(virtual_port, BIND_TIMEOUT).await?;
        Ok(Self::forward(link_udp, virtual_port, local_target_port))
    }

    fn forward(link_udp: impl ViewerSocket, virtual_port: u16, local_target_port: u16) -> Self {
        let link_udp = Arc::new(link_udp);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let (target, mut target_rx) = watch::channel(local_target_port);
        let task = tokio::spawn(async move {
            let started = Instant::now();
            let mut peers: HashMap<SocketAddr, PeerUdpRelay> = HashMap::new();
            let mut buf = vec![0u8; UDP_BUF_SIZE];
            let mut reap = tokio::time::interval(UDP_REAP_INTERVAL);
            reap.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    // The next packet of a flow then reaches the new host, which
                    // resets the connection so that the viewer opens another one.
                    Ok(()) = target_rx.changed() => peers.clear(),
                    _ = reap.tick() => {
                        let now_ms = started.elapsed().as_millis() as u64;
                        let cutoff = now_ms.saturating_sub(UDP_PEER_IDLE_TIMEOUT.as_millis() as u64);
                        peers.retain(|_, relay| {
                            !relay.reply_task.is_finished()
                                && relay.last_seen_ms.load(Ordering::Relaxed) >= cutoff
                        });
                    }
                    res = link_udp.recv_from(&mut buf) => {
                        let (size, remote_addr) = match res {
                            Ok(v) => v,
                            Err(err) if is_transient_udp_error(&err) => {
                                log::debug!("Host RustDesk Link UDP transient recv error on {virtual_port}: {err}");
                                continue;
                            }
                            Err(err) => {
                                log::debug!("Host RustDesk Link UDP recv on {virtual_port} ended: {err}");
                                break;
                            }
                        };
                        let now_ms = started.elapsed().as_millis() as u64;
                        if let Some(relay) = peers.get(&remote_addr) {
                            if !relay.reply_task.is_finished() {
                                relay.last_seen_ms.store(now_ms, Ordering::Relaxed);
                                let _ = relay.local_udp.send(&buf[..size]).await;
                                continue;
                            }
                            peers.remove(&remote_addr);
                        }

                        if peers.len() >= MAX_UDP_PEERS {
                            let cutoff = now_ms.saturating_sub(UDP_PEER_IDLE_TIMEOUT.as_millis() as u64);
                            peers.retain(|_, relay| {
                                !relay.reply_task.is_finished()
                                    && relay.last_seen_ms.load(Ordering::Relaxed) >= cutoff
                            });
                            if peers.len() >= MAX_UDP_PEERS {
                                continue;
                            }
                        }

                        let local_udp = match UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await {
                            Ok(sock) => {
                                enlarge_udp_buffers(&sock);
                                sock
                            }
                            Err(err) => {
                                log::debug!("Host RustDesk loopback UDP bind failed: {err}");
                                continue;
                            }
                        };
                        let local_target_port = *target_rx.borrow();
                        if let Err(err) = local_udp
                            .connect((Ipv4Addr::LOCALHOST, local_target_port))
                            .await
                        {
                            log::debug!(
                                "Host RustDesk loopback UDP connect 127.0.0.1:{local_target_port} failed: {err}"
                            );
                            continue;
                        }
                        let local_udp = Arc::new(local_udp);
                        let last_seen_ms = Arc::new(AtomicU64::new(now_ms));

                        let reply_local = Arc::clone(&local_udp);
                        let reply_mesh = Arc::clone(&link_udp);
                        let reply_seen = Arc::clone(&last_seen_ms);
                        let mut reply_shutdown = shutdown_rx.clone();
                        let reply_task = tokio::spawn(async move {
                            let mut reply_buf = vec![0u8; UDP_BUF_SIZE];
                            loop {
                                tokio::select! {
                                    biased;
                                    _ = reply_shutdown.changed() => {
                                        if *reply_shutdown.borrow() {
                                            break;
                                        }
                                    }
                                    res = reply_local.recv(&mut reply_buf) => {
                                        let n = match res {
                                            Ok(n) => n,
                                            Err(err) if is_transient_udp_error(&err) => {
                                                log::debug!("Host RustDesk loopback UDP transient recv error: {err}");
                                                continue;
                                            }
                                            Err(err) => {
                                                log::debug!("Host RustDesk loopback UDP recv ended: {err}");
                                                break;
                                            }
                                        };
                                        reply_seen.store(
                                            started.elapsed().as_millis() as u64,
                                            Ordering::Relaxed,
                                        );
                                        if let Err(err) = send_link_datagram(
                                            reply_mesh.as_ref(), &reply_buf[..n], remote_addr,
                                        ).await {
                                            if !is_transient_udp_error(&err) {
                                                log::debug!("Host RustDesk Link UDP send_to {remote_addr} ended: {err}");
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        });

                        let _ = local_udp.send(&buf[..size]).await;
                        peers.insert(
                            remote_addr,
                            PeerUdpRelay {
                                local_udp,
                                last_seen_ms,
                                reply_task,
                            },
                        );
                    }
                }
            }
            drop(peers);
        });
        Self {
            target,
            shutdown_tx,
            task: Some(task),
        }
    }

    pub fn local_target_port(&self) -> u16 {
        *self.target.borrow()
    }

    /// Changes the local port when another host process takes over the session.
    #[cfg(feature = "host")]
    pub(crate) fn target(&self) -> watch::Sender<u16> {
        self.target.clone()
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(t) = self.task.take() {
            t.abort();
            let _ = t.await;
        }
    }
}

impl Drop for HostViewerUdpTunnel {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

#[cfg(all(test, unix, feature = "host"))]
impl ViewerListener for tokio::net::TcpListener {
    type Stream = TcpStream;
    async fn accept(&mut self) -> std::io::Result<TcpStream> {
        tokio::net::TcpListener::accept(self).await.map(|(s, _)| s)
    }
}

#[cfg(all(test, unix, feature = "host"))]
impl HostViewerTcpTunnel {
    pub(crate) fn loopback(
        listener: tokio::net::TcpListener,
        target: u16,
        grace: Duration,
    ) -> Self {
        Self::forward(listener, target, grace)
    }
}

#[cfg(all(test, feature = "host"))]
mod tests {
    use super::*;

    impl ViewerSocket for UdpSocket {
        async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
            UdpSocket::recv_from(self, buf).await
        }

        async fn send_to(&self, buf: &[u8], to: SocketAddr) -> std::io::Result<usize> {
            UdpSocket::send_to(self, buf, to).await
        }
    }

    #[tokio::test]
    async fn a_stalled_link_send_drops_only_that_datagram() {
        use std::sync::atomic::AtomicBool;

        struct StallFirstSend {
            socket: UdpSocket,
            first: AtomicBool,
        }

        impl ViewerSocket for StallFirstSend {
            async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
                self.socket.recv_from(buf).await
            }

            async fn send_to(&self, buf: &[u8], to: SocketAddr) -> std::io::Result<usize> {
                if self.first.swap(false, Ordering::Relaxed) {
                    return std::future::pending().await;
                }
                self.socket.send_to(buf, to).await
            }
        }

        let bind = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0));
        let link = StallFirstSend {
            socket: bind().await.unwrap(),
            first: AtomicBool::new(true),
        };
        let (viewer, host) = (bind().await.unwrap(), bind().await.unwrap());
        viewer
            .connect(link.socket.local_addr().unwrap())
            .await
            .unwrap();
        let tunnel = HostViewerUdpTunnel::forward(link, 0, host.local_addr().unwrap().port());
        tokio::time::timeout(Duration::from_secs(2), async {
            let mut buf = [0u8; 16];
            viewer.send(b"ping").await.unwrap();
            let (_, from) = host.recv_from(&mut buf).await.unwrap();
            host.send_to(b"stalled", from).await.unwrap();
            host.send_to(b"next", from).await.unwrap();
            let n = viewer.recv(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"next");
        })
        .await
        .expect("stalled Link send blocked the next reply");
        tunnel.shutdown().await;
    }

    #[tokio::test]
    async fn an_open_udp_flow_continues_with_the_new_host() {
        let bind = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0));
        let (link, viewer) = (bind().await.unwrap(), bind().await.unwrap());
        let hosts = [bind().await.unwrap(), bind().await.unwrap()];
        let ports = hosts.each_ref().map(|h| h.local_addr().unwrap().port());
        viewer.connect(link.local_addr().unwrap()).await.unwrap();
        let tunnel = HostViewerUdpTunnel::forward(link, 0, ports[0]);
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut buf = [0u8; 16];
            for (host, port) in hosts.iter().zip(ports) {
                tunnel.target().send_replace(port);
                viewer.send(b"ping").await.unwrap();
                let (n, from) = UdpSocket::recv_from(host, &mut buf).await.unwrap();
                assert_eq!(&buf[..n], b"ping");
                UdpSocket::send_to(host, &port.to_be_bytes(), from)
                    .await
                    .unwrap();
                let n = viewer.recv(&mut buf).await.unwrap();
                assert_eq!(buf[..n], port.to_be_bytes());
            }
        })
        .await
        .unwrap();
        assert_eq!(tunnel.local_target_port(), ports[1]);
    }
}
