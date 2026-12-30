//! Loopback viewer tunnels for desktop and mobile sessions.
//!
//! - [`ViewerUdpTunnel`]: forwards native `openbitfun-rd` KCP-over-UDP datagrams over
//!   [`openbitfun_link::LinkUdpSocket`] with per-flow isolation (so Remote Desktop video
//!   and concurrent File Transfer / reconnect KCP streams never collide).
//! - [`ViewerTunnel`]: TCP loopback tunnel used by the host-rendered Web Viewer fallback
//!   on phones and desktops without the native client.
//!
//! Dropping either tunnel cancels its entire task group, including in-progress dials.
use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use openbitfun_link::{
    enlarge_udp_buffers, Link, LinkStream, LinkUdpSocket, MESH_REMOTE_DESKTOP_PORT_FIRST,
    MESH_REMOTE_DESKTOP_PORT_LAST,
};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout_at, Instant};

use crate::ports::is_viewer_port;
use crate::tunnel::{is_transient_udp_error, send_link_datagram};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CONNECTIONS: usize = 24;
const UDP_BUF_SIZE: usize = 2048;
const MAX_UDP_FLOWS: usize = 16;
const UDP_FLOW_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const UDP_REAP_INTERVAL: Duration = Duration::from_secs(15);
const UDP_PER_PORT_BIND_TIMEOUT: Duration = Duration::from_secs(2);
/// Controller UDP ports occupy the part of Link's remote desktop range
/// below the first RustDesk host slot.
const CONTROLLER_UDP_PORT_FIRST: u16 = MESH_REMOTE_DESKTOP_PORT_FIRST;
const CONTROLLER_UDP_PORT_LAST: u16 = 48010;

pub struct ViewerTunnel {
    port: u16,
    listener: Option<JoinHandle<()>>,
}

impl Drop for ViewerTunnel {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.abort();
        }
    }
}

impl ViewerTunnel {
    pub fn validate_target(device: &str, port: u16) -> Result<(), String> {
        if !openbitfun_link::handshake::valid_device_id(device) {
            return Err("unsupported: invalid target device id for remote desktop tunnel".into());
        }
        if !is_viewer_port(port) {
            return Err(format!(
                "unsupported: remote desktop tunnel port {port} is not a viewer endpoint"
            ));
        }
        Ok(())
    }

    pub async fn open(link: Arc<Link>, device: String, port: u16) -> Result<Self, String> {
        Self::validate_target(&device, port)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| "viewer_bind_failed")?;
        let local_port = listener
            .local_addr()
            .map_err(|_| "viewer_bind_failed")?
            .port();
        let listener = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = connections.join_next(), if !connections.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((mut local, _)) = accepted else { break };
                        if connections.len() >= MAX_CONNECTIONS { continue; }
                        let link = link.clone();
                        let device = device.clone();
                        connections.spawn(async move {
                            let _ = local.set_nodelay(true);
                            let dial = connect(&link, &device, port);
                            if let Some(mut remote) = dial_while_open(&mut local, dial).await {
                                let _ = tokio::io::copy_bidirectional_with_sizes(
                                    &mut local, &mut remote, 16 * 1024, 64 * 1024,
                                ).await;
                            }
                        });
                    }
                }
            }
        });
        Ok(Self {
            port: local_port,
            listener: Some(listener),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn shutdown(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.abort();
            let _ = listener.await;
        }
    }
}

struct ClientUdpFlow {
    link_udp: Arc<LinkUdpSocket>,
    last_seen_ms: Arc<AtomicU64>,
    reply_task: JoinHandle<()>,
}

impl Drop for ClientUdpFlow {
    fn drop(&mut self) {
        self.reply_task.abort();
    }
}

/// Loopback UDP <-> Link virtual UDP forwarder for native `openbitfun-rd` KCP sessions.
///
/// Each distinct local UDP source port opened by `openbitfun-rd` (primary desktop stream,
/// concurrent file transfer, or reconnect) receives its own Link virtual UDP socket
/// in the controller port range. This admits replies through EasyTier's UDP allowlist
/// and isolates concurrent KCP streams.
pub struct ViewerUdpTunnel {
    port: u16,
    shutdown_tx: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl Drop for ViewerUdpTunnel {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl ViewerUdpTunnel {
    pub async fn open(link: Arc<Link>, device: String, port: u16) -> Result<Self, String> {
        ViewerTunnel::validate_target(&device, port)?;
        let remote_ip = resolve_peer_virtual_ip(&link, &device, CONNECT_TIMEOUT).await?;
        let remote_addr = SocketAddr::new(IpAddr::V4(remote_ip), port);

        // Pre-bind one virtual UDP socket inside the EasyTier UDP allowlist so any
        // bind/stack error fails fast before launching the native viewer process.
        let mut initial_link_udp =
            Some(Arc::new(bind_controller_udp(&link, CONNECT_TIMEOUT).await?));

        let local_udp = Arc::new(
            UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .map_err(|_| "viewer_bind_failed")?,
        );
        enlarge_udp_buffers(&local_udp);
        let local_port = local_udp
            .local_addr()
            .map_err(|_| "viewer_bind_failed")?
            .port();

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            let started = Instant::now();
            let mut flows: HashMap<SocketAddr, ClientUdpFlow> = HashMap::new();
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
                    _ = reap.tick() => {
                        let now_ms = started.elapsed().as_millis() as u64;
                        let cutoff = now_ms.saturating_sub(UDP_FLOW_IDLE_TIMEOUT.as_millis() as u64);
                        flows.retain(|_, flow| {
                            !flow.reply_task.is_finished()
                                && flow.last_seen_ms.load(Ordering::Relaxed) >= cutoff
                        });
                    }
                    res = local_udp.recv_from(&mut buf) => {
                        let (size, client_addr) = match res {
                            Ok(v) => v,
                            Err(err) if is_transient_udp_error(&err) => {
                                // Windows WinSock returns WSAECONNRESET (10054) when a prior
                                // `send_to` hit a closed client port (e.g. closing a file-transfer
                                // sub-window). Never tear down the tunnel for other active flows.
                                log::debug!("Viewer loopback UDP transient recv error: {err}");
                                continue;
                            }
                            Err(err) => {
                                log::debug!("Viewer loopback UDP recv ended: {err}");
                                break;
                            }
                        };
                        let now_ms = started.elapsed().as_millis() as u64;
                        if let Some(flow) = flows.get(&client_addr) {
                            if !flow.reply_task.is_finished() {
                                flow.last_seen_ms.store(now_ms, Ordering::Relaxed);
                                let _ = send_link_datagram(
                                    flow.link_udp.as_ref(), &buf[..size], remote_addr,
                                ).await;
                                continue;
                            }
                            flows.remove(&client_addr);
                        }

                        if flows.len() >= MAX_UDP_FLOWS {
                            let cutoff = now_ms.saturating_sub(UDP_FLOW_IDLE_TIMEOUT.as_millis() as u64);
                            flows.retain(|_, flow| {
                                !flow.reply_task.is_finished()
                                    && flow.last_seen_ms.load(Ordering::Relaxed) >= cutoff
                            });
                            if flows.len() >= MAX_UDP_FLOWS {
                                continue;
                            }
                        }

                        let link_udp = if let Some(sock) = initial_link_udp.take() {
                            sock
                        } else {
                            match bind_controller_udp(&link, CONNECT_TIMEOUT).await {
                                Ok(sock) => Arc::new(sock),
                                Err(err) => {
                                    log::debug!("Viewer Link UDP bind for flow {client_addr} failed: {err}");
                                    continue;
                                }
                            }
                        };

                        let last_seen_ms = Arc::new(AtomicU64::new(now_ms));
                        let reply_mesh = Arc::clone(&link_udp);
                        let reply_local = Arc::clone(&local_udp);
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
                                    res = reply_mesh.recv_from(&mut reply_buf) => {
                                        let (n, from) = match res {
                                            Ok(v) => v,
                                            Err(err) if is_transient_udp_error(&err) => {
                                                log::debug!("Viewer Link UDP transient recv error: {err}");
                                                continue;
                                            }
                                            Err(err) => {
                                                log::debug!("Viewer Link UDP recv ended: {err}");
                                                break;
                                            }
                                        };
                                        if from != remote_addr {
                                            continue;
                                        }
                                        reply_seen.store(
                                            started.elapsed().as_millis() as u64,
                                            Ordering::Relaxed,
                                        );
                                        if let Err(err) = reply_local.send_to(&reply_buf[..n], client_addr).await {
                                            if !is_transient_udp_error(&err) {
                                                log::debug!("Viewer loopback UDP send_to {client_addr} ended: {err}");
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        });

                        let _ = send_link_datagram(link_udp.as_ref(), &buf[..size], remote_addr).await;
                        flows.insert(
                            client_addr,
                            ClientUdpFlow {
                                link_udp,
                                last_seen_ms,
                                reply_task,
                            },
                        );
                    }
                }
            }
            drop(flows);
        });

        Ok(Self {
            port: local_port,
            shutdown_tx,
            task: Some(task),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn shutdown(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

async fn bind_controller_udp(link: &Link, timeout: Duration) -> Result<LinkUdpSocket, String> {
    const { assert!(CONTROLLER_UDP_PORT_LAST <= MESH_REMOTE_DESKTOP_PORT_LAST) };
    tokio::time::timeout(
        timeout,
        link.bind_udp_in_range(
            CONTROLLER_UDP_PORT_FIRST,
            CONTROLLER_UDP_PORT_LAST,
            UDP_PER_PORT_BIND_TIMEOUT,
        ),
    )
    .await
    .map_err(|_| "mesh_unreachable: timed out binding Link UDP viewer socket".to_string())?
}

async fn resolve_peer_virtual_ip(
    link: &Link,
    device: &str,
    timeout: Duration,
) -> Result<Ipv4Addr, String> {
    retry_dial(timeout, |_| async {
        link.peer_virtual_ip(device)
            .await
            .ok_or_else(|| format!("mesh_unreachable: virtual IP unavailable for peer {device}"))
    })
    .await
}

/// A WebSocket can be abandoned while Link is still looking up the route.
/// Drain the initial HTTP request into a bounded buffer so EOF cancels that
/// specific dial. Otherwise an obsolete upgrade can reach the host *after*
/// a replacement socket. Never resend bytes following a failed write.
async fn dial_while_open<T: tokio::io::AsyncWrite + Unpin>(
    local: &mut (impl tokio::io::AsyncRead + Unpin),
    dial: impl Future<Output = Result<T, String>>,
) -> Option<T> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut request = Vec::with_capacity(8192);
    tokio::pin!(dial);
    loop {
        tokio::select! {
            biased;
            result = local.read_buf(&mut request), if request.len() < request.capacity() => {
                if result.ok()? == 0 {
                    return None;
                }
            }
            result = &mut dial => {
                let mut remote = result.ok()?;
                remote.write_all(&request).await.ok()?;
                return Some(remote);
            }
        }
    }
}

pub(crate) async fn connect(link: &Link, device: &str, port: u16) -> Result<LinkStream, String> {
    retry_dial(CONNECT_TIMEOUT, |remaining| {
        link.connect(device, port, remaining)
    })
    .await
}

/// A newly announced virtual listener can refuse the first SYN while the
/// route converges. Only retry an unopened Link transport. Never retry an
/// authentication failure or replay any viewer, file or clipboard data.
async fn retry_dial<T, Fut>(
    timeout: Duration,
    mut dial: impl FnMut(Duration) -> Fut,
) -> Result<T, String>
where
    Fut: Future<Output = Result<T, String>>,
{
    let deadline = Instant::now() + timeout;
    let mut delays = [40, 100, 250, 500, 1000]
        .into_iter()
        .map(Duration::from_millis);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let result = timeout_at(deadline, dial(remaining))
            .await
            .map_err(|_| "mesh_unreachable: viewer connection timed out")?;
        let Err(error) = result else { return result };
        if !error.starts_with("mesh_unreachable:") {
            return Err(error);
        }
        let Some(delay) = delays.next() else {
            return Err(error);
        };
        if Instant::now() + delay >= deadline {
            return Err(error);
        }
        sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn abandoning_a_loopback_upgrade_cancels_its_pending_dial() {
        use tokio::io::{duplex, AsyncWriteExt, DuplexStream};
        let (mut browser, mut tunnel) = duplex(1024);
        browser
            .write_all(b"GET /stream HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        drop(browser);
        let dial = std::future::pending::<Result<DuplexStream, String>>();
        let result =
            tokio::time::timeout(Duration::from_secs(1), dial_while_open(&mut tunnel, dial))
                .await
                .unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn pending_upgrade_is_forwarded_once_and_in_order_across_buffer_limit() {
        use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
        for size in [700, 9000] {
            let (mut browser, mut tunnel) = duplex(10000);
            let (remote, mut host) = duplex(10000);
            let request: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
            browser.write_all(&request).await.unwrap();
            let mut socket = dial_while_open(&mut tunnel, std::future::ready(Ok(remote)))
                .await
                .unwrap();
            drop(browser);
            tokio::io::copy(&mut tunnel, &mut socket).await.unwrap();
            drop(socket);
            let mut received = Vec::new();
            host.read_to_end(&mut received).await.unwrap();
            assert_eq!(request, received);
        }
    }

    #[tokio::test]
    async fn listener_can_become_reachable_within_one_deadline() {
        let mut attempts = 0;
        let mut previous = Duration::MAX;
        let result = retry_dial(Duration::from_secs(2), |remaining| {
            attempts += 1;
            assert!(remaining < previous);
            previous = remaining;
            std::future::ready(if attempts == 1 {
                Err("mesh_unreachable: connection refused".into())
            } else {
                Ok(123)
            })
        })
        .await;
        assert_eq!(result, Ok(123));
        assert_eq!(attempts, 2);
    }

    #[tokio::test]
    async fn stops_immediately_for_account_errors_and_respects_total_deadline() {
        for (error, timeout) in [
            ("mesh_signed_out: unavailable", Duration::from_secs(2)),
            ("mesh_controller: not a host", Duration::from_secs(2)),
            ("mesh_unreachable: offline", Duration::from_millis(5)),
        ] {
            let mut attempts = 0;
            let result = retry_dial(timeout, |_| {
                attempts += 1;
                std::future::ready(Err::<(), _>(error.to_string()))
            })
            .await;
            assert_eq!(result, Err(error.to_string()));
            assert_eq!(attempts, 1);
        }
        let stalled =
            retry_dial::<(), _>(Duration::from_millis(10), |_| std::future::pending()).await;
        assert!(stalled.unwrap_err().contains("timed out"));
    }

    #[test]
    fn controller_udp_port_range_is_allowlisted_and_disjoint_from_host_slots() {
        const { assert!(CONTROLLER_UDP_PORT_FIRST >= MESH_REMOTE_DESKTOP_PORT_FIRST) };
        const { assert!(CONTROLLER_UDP_PORT_LAST <= MESH_REMOTE_DESKTOP_PORT_LAST) };
        assert!(
            CONTROLLER_UDP_PORT_LAST - CONTROLLER_UDP_PORT_FIRST + 1 >= MAX_UDP_FLOWS as u16,
            "controller UDP port sub-range must hold at least MAX_UDP_FLOWS concurrent flows"
        );
        for &slot in &crate::ports::STREAM_SLOTS {
            assert!(
                !(CONTROLLER_UDP_PORT_FIRST..=CONTROLLER_UDP_PORT_LAST).contains(&slot),
                "host STREAM_SLOT {slot} overlaps controller UDP range {CONTROLLER_UDP_PORT_FIRST}..={CONTROLLER_UDP_PORT_LAST}"
            );
        }
    }

    #[test]
    fn transient_udp_errors_include_windows_wsaeconnreset_and_exclude_fatal() {
        use std::io::{Error, ErrorKind};
        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionRefused,
            ErrorKind::Interrupted,
            ErrorKind::WouldBlock,
            ErrorKind::TimedOut,
        ] {
            assert!(is_transient_udp_error(&Error::from(kind)));
        }
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::AddrNotAvailable,
            ErrorKind::InvalidInput,
            ErrorKind::BrokenPipe,
        ] {
            assert!(!is_transient_udp_error(&Error::from(kind)));
        }
    }
}
