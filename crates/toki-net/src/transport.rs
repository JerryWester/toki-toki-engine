//! How packets reach the other player.

/// An unreliable packet link to the one other player.
///
/// Packets may be lost, repeated or reordered; GGRS copes with all three.
/// Neither call may block.
pub trait Transport {
    fn send(&mut self, packet: &[u8]);

    /// Every packet that arrived since the last call.
    fn receive(&mut self) -> Vec<Vec<u8>>;
}

/// UDP straight to the other player's address. There is no NAT traversal, so
/// over the internet one side needs a forwarded port or a VPN.
#[cfg(not(target_arch = "wasm32"))]
pub struct UdpTransport {
    socket: std::net::UdpSocket,
    peer: std::net::SocketAddr,
}

#[cfg(not(target_arch = "wasm32"))]
impl UdpTransport {
    /// Listens on `port` and talks to `peer`, ignoring everyone else.
    pub fn new(port: u16, peer: std::net::SocketAddr) -> std::io::Result<Self> {
        let socket = socket_to(port, peer)?;
        Ok(Self { socket, peer })
    }

    pub fn local_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.socket.local_addr()
    }
}

/// A socket on `port` that can reach `peer`, and does not block.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn socket_to(
    port: u16,
    peer: std::net::SocketAddr,
) -> std::io::Result<std::net::UdpSocket> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    // Two games on one machine stay on the loopback device, which keeps the
    // firewall out of it.
    let local = match peer.ip() {
        IpAddr::V4(ip) if ip.is_loopback() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(ip) if ip.is_loopback() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    let socket = std::net::UdpSocket::bind((local, port))?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

#[cfg(not(target_arch = "wasm32"))]
impl Transport for UdpTransport {
    fn send(&mut self, packet: &[u8]) {
        if let Err(e) = self.socket.send_to(packet, self.peer) {
            // Same as a lost packet.
            log::debug!("UDP send to {}: {e}", self.peer);
        }
    }

    fn receive(&mut self) -> Vec<Vec<u8>> {
        use std::io::ErrorKind;
        let mut packets = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((len, from)) if from == self.peer => packets.push(buffer[..len].to_vec()),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return packets,
                // Windows reports an earlier send that nobody listened to
                // here; the other game may just not be running yet.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
                Err(e) => {
                    log::debug!("UDP receive: {e}");
                    return packets;
                }
            }
        }
    }
}
