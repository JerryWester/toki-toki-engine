//! Runs the [`Server`] on real sockets.

use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::{MAX_PACKET, Server, ToClient, socket};

/// How often it looks for matches and for players who are gone.
const UPDATE: Duration = Duration::from_millis(100);
/// Packets that wait to be read. More are dropped, as UDP may.
const QUEUE: usize = 4096;

/// Serves players for good. The sockets have to block, as those of
/// [`socket::bind`] do.
pub fn serve(sockets: &[UdpSocket]) -> std::io::Result<()> {
    let (sender, packets) = mpsc::sync_channel(QUEUE);
    for (index, socket) in sockets.iter().enumerate() {
        let (socket, sender) = (socket.try_clone()?, sender.clone());
        std::thread::spawn(move || {
            let mut buffer = [0; MAX_PACKET];
            loop {
                match socket::receive(&socket, &mut buffer) {
                    Some((from, packet)) => {
                        let _ = sender.try_send((index, from, packet.to_vec()));
                    }
                    // Whatever is wrong, it should not keep a processor busy.
                    None => std::thread::sleep(UPDATE),
                }
            }
        });
    }
    let send = |socket: &UdpSocket, to: SocketAddr, message: ToClient| {
        if let Err(e) = socket.send_to(&message.encode(), to) {
            log::debug!("sending to {to}: {e}");
        }
    };
    let mut server = Server::new(Instant::now());
    let mut last_update = Instant::now();
    let mut waiting = 0;
    loop {
        if let Ok((index, from, packet)) = packets.recv_timeout(UPDATE)
            && let Some(answer) = server.receive(Instant::now(), from, &packet)
        {
            send(&sockets[index], from, answer);
        }
        if last_update.elapsed() < UPDATE {
            continue;
        }
        last_update = Instant::now();
        let matched = server.update(last_update);
        if !matched.is_empty() {
            log::info!("two players matched");
        }
        for (to, message) in matched {
            for socket in sockets {
                let same = (socket.local_addr()).is_ok_and(|a| a.is_ipv4() == to.is_ipv4());
                if same {
                    send(socket, to, message.clone());
                }
            }
        }
        if server.waiting() != waiting {
            waiting = server.waiting();
            log::info!("{waiting} waiting");
        }
    }
}
