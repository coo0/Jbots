//! The EasyTier fork's own test target does not build here, so its socket setup is
//! checked from the crate that relies on it.

use std::net::{Ipv4Addr, SocketAddr};

use easytier::tunnel::common::{bind, BindDev};
use openbitfun_link::enlarge_udp_buffers;
use socket2::SockRef;
use tokio::net::UdpSocket;

fn buffers(socket: &UdpSocket) -> (usize, usize) {
    let socket = SockRef::from(socket);
    (
        socket.recv_buffer_size().expect("receive buffer size"),
        socket.send_buffer_size().expect("send buffer size"),
    )
}

#[tokio::test]
async fn link_and_loopback_udp_sockets_get_enlarged_buffers() {
    let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));

    let loopback = UdpSocket::bind(any).await.expect("bind loopback socket");
    let (recv_default, send_default) = buffers(&loopback);
    enlarge_udp_buffers(&loopback);
    let (recv, send) = buffers(&loopback);
    // How far they grow is up to the system's limits; they never shrink.
    assert!(recv >= recv_default && send >= send_default);
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        assert!(recv > recv_default && send > send_default);
    }

    let tunnel: UdpSocket = bind()
        .addr(any)
        .dev(BindDev::Disabled)
        .call()
        .await
        .expect("bind tunnel socket");
    assert_eq!(buffers(&tunnel), (recv, send));

    // The enlarged sockets still carry a full-size datagram.
    let payload = vec![7u8; 1400];
    let target = tunnel.local_addr().expect("tunnel address");
    loopback.send_to(&payload, target).await.expect("send");
    let mut received = vec![0u8; 2048];
    let (len, from) = tunnel.recv_from(&mut received).await.expect("receive");
    assert_eq!(&received[..len], &payload[..]);
    assert_eq!(from, loopback.local_addr().expect("loopback address"));
}
