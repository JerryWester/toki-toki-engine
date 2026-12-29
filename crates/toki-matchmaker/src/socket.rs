//! The UDP sockets of both the server and the game.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};

use socket2::{Domain, Protocol, Socket, Type};

/// Listens on this address. A socket for IPv6 takes no IPv4 packets, so there
/// can be one of each on the same port.
pub fn bind(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    if address.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.bind(&address.into())?;
    Ok(socket.into())
}

/// The next packet that arrived at a socket that does not block, and who sent
/// it.
pub fn receive<'a>(socket: &UdpSocket, buffer: &'a mut [u8]) -> Option<(SocketAddr, &'a [u8])> {
    // Windows reports an earlier send that nobody listened to here. That says
    // nothing about the next packet, but it should not go on forever.
    for _ in 0..100 {
        match socket.recv_from(buffer) {
            Ok((len, from)) => return Some((from, &buffer[..len])),
            Err(e) if is_about_a_send(&e) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return None,
            Err(e) => {
                log::debug!("UDP receive: {e}");
                return None;
            }
        }
    }
    None
}

/// Whether an error while receiving is about a packet that was sent before, or
/// about one that was too long.
pub(crate) fn is_about_a_send(e: &io::Error) -> bool {
    /// `WSAEMSGSIZE`, for a packet that does not fit, and `WSAENETRESET`.
    const ON_WINDOWS: [i32; 2] = [10040, 10052];
    matches!(
        e.kind(),
        ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::Interrupted
    ) || (cfg!(windows)
        && e.raw_os_error()
            .is_some_and(|code| ON_WINDOWS.contains(&code)))
}
