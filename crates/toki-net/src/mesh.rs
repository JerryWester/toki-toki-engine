//! The direct ways between the guests of a room. The host introduces them to
//! each other, and both send to every address of the other at the same time, as
//! in a [`crate::Search`]. A pair without a way that works goes on through the
//! host, so nobody has to agree on anything here: each side uses the ways that
//! answer it.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use toki_matchmaker::MOST_PLACES;

use crate::connection::tag;
use crate::search::{MOST_WAYS, kind, punch_packet, read_punch};

/// How long all addresses are tried.
const TRY_FOR: Duration = Duration::from_secs(6);
const TRY_INTERVAL: Duration = Duration::from_millis(50);
/// Between two probes of a way that has worked. They also keep it open.
const PROBE_INTERVAL: Duration = Duration::from_millis(500);
/// Without an answer for this long, a way counts as closed until the next one.
const OPEN_FOR: Duration = Duration::from_secs(2);
/// Routers forget a socket that sends nothing, often after half a minute. Then
/// it would get a new address, which the host does not know.
const KEEP_INTERVAL: Duration = Duration::from_secs(15);

/// What the host tells a guest about another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Introduction {
    /// The other one's place in the room.
    pub place: u8,
    /// Only these two and the host know it.
    pub secret: u128,
    pub addresses: Vec<SocketAddr>,
}

/// A socket of this machine, and the server's side of it if there is one.
pub(crate) struct Line {
    pub socket: UdpSocket,
    pub server: Option<SocketAddr>,
}

struct Way {
    line: usize,
    address: SocketAddr,
    /// Something with the secret came from there.
    is_proven: bool,
    last_echo: Option<Instant>,
    /// In milliseconds, smoothed.
    ping: f32,
}

impl Way {
    fn is_open(&self) -> bool {
        self.last_echo.is_some_and(|t| t.elapsed() < OPEN_FOR)
    }
}

/// Another guest.
struct Other {
    secret: u128,
    since: Instant,
    last_probe: Option<Instant>,
    ways: Vec<Way>,
    /// What the log says.
    was_open: Option<bool>,
}

impl Other {
    fn way(&mut self, line: usize, address: SocketAddr) -> Option<&mut Way> {
        let at = self.ways.iter().position(|w| w.address == address);
        if at.is_none() && self.ways.len() < MOST_WAYS {
            self.ways.push(Way {
                line,
                address,
                is_proven: false,
                last_echo: None,
                ping: 0.0,
            });
            return self.ways.last_mut();
        }
        self.ways.get_mut(at?)
    }

    /// The fastest that works now.
    fn best(&self) -> Option<&Way> {
        let open = self.ways.iter().filter(|w| w.is_open());
        open.min_by(|a, b| a.ping.total_cmp(&b.ping))
    }
}

/// A guest's ways to the other guests.
pub(crate) struct Mesh {
    lines: Vec<Line>,
    /// By their places in the room.
    others: [Option<Other>; MOST_PLACES],
    started: Instant,
    last_kept: Option<Instant>,
}

fn send(socket: &UdpSocket, to: SocketAddr, packet: &[u8]) {
    if let Err(e) = socket.send_to(packet, to) {
        // Same as a lost packet.
        log::debug!("UDP send to {to}: {e}");
    }
}

impl Mesh {
    pub fn new(lines: Vec<Line>) -> Self {
        Self {
            lines,
            others: Default::default(),
            started: Instant::now(),
            last_kept: None,
        }
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// The host says this over and over.
    pub fn meet(&mut self, introduction: Introduction) {
        let Some(other) = self.others.get_mut(usize::from(introduction.place)) else {
            return;
        };
        if (other.as_ref()).is_some_and(|known| known.secret == introduction.secret) {
            return;
        }
        let mut new = Other {
            secret: introduction.secret,
            since: Instant::now(),
            last_probe: None,
            ways: Vec::new(),
            was_open: None,
        };
        for address in introduction.addresses {
            let is_same =
                |l: &Line| (l.socket.local_addr()).is_ok_and(|a| a.is_ipv4() == address.is_ipv4());
            if let Some(line) = self.lines.iter().position(is_same) {
                new.way(line, address);
            }
        }
        *other = Some(new);
    }

    /// Forgets those who are not in the room any more.
    pub fn keep(&mut self, is_there: impl Fn(usize) -> bool) {
        for (place, other) in self.others.iter_mut().enumerate() {
            if !is_there(place) {
                *other = None;
            }
        }
    }

    /// Takes in a packet that is not from the host. Returns whose it is if it is
    /// not only about the way.
    pub fn receive(&mut self, line: usize, from: SocketAddr, packet: &[u8]) -> Option<usize> {
        let clock = self.clock();
        let mut others = self.others.iter_mut().enumerate();
        if packet.first() != Some(&tag::PUNCH) {
            let is_from = |w: &Way| w.is_proven && w.address == from;
            return others
                .find(|(_, o)| o.as_ref().is_some_and(|o| o.ways.iter().any(is_from)))
                .map(|(place, _)| place);
        }
        let (other, (kind, number)) = others.find_map(|(_, other)| {
            let other = other.as_mut()?;
            let read = read_punch(other.secret, packet)?;
            Some((other, read))
        })?;
        let secret = other.secret;
        // The router of the other one may use another port than the host saw.
        let way = other.way(line, from)?;
        way.is_proven = true;
        match kind {
            kind::PROBE => {
                let echo = punch_packet(secret, kind::ECHO, number);
                send(&self.lines[line].socket, from, &echo);
            }
            kind::ECHO => {
                let ping = clock.wrapping_sub(number) as f32;
                way.ping = match way.last_echo {
                    Some(_) => way.ping + (ping - way.ping) * 0.2,
                    None => ping,
                };
                way.last_echo = Some(Instant::now());
            }
            _ => {}
        }
        None
    }

    /// Milliseconds since the start.
    fn clock(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    /// Call every frame.
    pub fn update(&mut self) {
        let clock = self.clock();
        if self.last_kept.is_none_or(|t| t.elapsed() >= KEEP_INTERVAL) {
            self.last_kept = Some(Instant::now());
            for line in &self.lines {
                // The server does not care for it.
                if let Some(server) = line.server {
                    send(&line.socket, server, &[tag::KEEP]);
                }
            }
        }
        for (place, other) in self.others.iter_mut().enumerate() {
            let Some(other) = other else {
                continue;
            };
            let is_trying = other.since.elapsed() < TRY_FOR;
            if !is_trying {
                // Nobody should get packets for longer who never wanted any.
                other.ways.retain(|w| w.is_proven);
            }
            let way = other.best();
            let is_open = way.is_some();
            if other.was_open != Some(is_open) && (is_open || !is_trying) {
                match way {
                    Some(w) => log::info!(
                        "room: direct way to place {place} over {}, {:.0} ms",
                        w.address,
                        w.ping
                    ),
                    None => log::info!("room: no direct way to place {place}, only the host"),
                }
                other.was_open = Some(is_open);
            }
            let interval = match is_trying {
                true => TRY_INTERVAL,
                false => PROBE_INTERVAL,
            };
            if other.last_probe.is_some_and(|t| t.elapsed() < interval) {
                continue;
            }
            other.last_probe = Some(Instant::now());
            let probe = punch_packet(other.secret, kind::PROBE, clock);
            for way in &other.ways {
                send(&self.lines[way.line].socket, way.address, &probe);
            }
        }
    }

    /// Whether there is a way that works now.
    pub fn reaches(&self, place: usize) -> bool {
        self.best(place).is_some()
    }

    fn best(&self, place: usize) -> Option<&Way> {
        self.others.get(place)?.as_ref()?.best()
    }

    pub fn send(&self, place: usize, packet: &[u8]) {
        if let Some(way) = self.best(place) {
            send(&self.lines[way.line].socket, way.address, packet);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_matchmaker::{MAX_PACKET, socket};

    fn mesh() -> (Mesh, SocketAddr) {
        let socket = socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        socket.set_nonblocking(true).unwrap();
        let address = socket.local_addr().unwrap();
        let server = None;
        (Mesh::new(vec![Line { socket, server }]), address)
    }

    fn introduce(mesh: &mut Mesh, place: u8, secret: u128, address: SocketAddr) {
        mesh.meet(Introduction {
            place,
            secret,
            addresses: vec![address],
        });
    }

    /// Everything but probes and echoes that arrives within a while.
    fn run(all: &mut [&mut Mesh]) -> Vec<(usize, usize)> {
        let mut got = Vec::new();
        let start = Instant::now();
        let mut buffer = [0; MAX_PACKET];
        while start.elapsed() < Duration::from_millis(150) {
            for (i, mesh) in all.iter_mut().enumerate() {
                mesh.update();
                let socket = mesh.lines[0].socket.try_clone().unwrap();
                while let Some((from, packet)) = socket::receive(&socket, &mut buffer) {
                    got.extend(mesh.receive(0, from, packet).map(|place| (i, place)));
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        got
    }

    #[test]
    fn two_guests_find_a_way_even_if_one_address_is_wrong() {
        let ((mut a, at_a), (mut b, _)) = (mesh(), mesh());
        // Nobody is where the host saw the second one.
        let (_nobody, nowhere) = mesh();
        introduce(&mut a, 2, 7, nowhere);
        introduce(&mut b, 1, 7, at_a);
        run(&mut [&mut a, &mut b]);
        assert!(a.reaches(2) && b.reaches(1) && !a.reaches(1));
        a.send(2, &[tag::MATCH, 1]);
        b.send(1, &[tag::MATCH, 1]);
        let mut got = run(&mut [&mut a, &mut b]);
        got.sort();
        assert_eq!(got, [(0, 2), (1, 1)]);
        // Somebody else takes the place.
        introduce(&mut a, 2, 8, nowhere);
        assert!(!a.reaches(2));
        b.keep(|_| false);
        assert!(!b.reaches(1));
    }

    #[test]
    fn nobody_gets_in_without_the_secret() {
        let ((mut a, at_a), (mut b, at_b)) = (mesh(), mesh());
        introduce(&mut a, 2, 7, at_b);
        introduce(&mut b, 1, 6, at_a);
        run(&mut [&mut a, &mut b]);
        assert!(!a.reaches(2) && !b.reaches(1));
        send(&b.lines[0].socket, at_a, &[tag::MATCH, 1]);
        assert_eq!(run(&mut [&mut a, &mut b]), []);
        // After a while, it is left at that.
        let past = Instant::now().checked_sub(TRY_FOR).unwrap();
        a.others[2].as_mut().unwrap().since = past;
        a.update();
        assert!(a.others[2].as_ref().unwrap().ways.is_empty());
    }
}
