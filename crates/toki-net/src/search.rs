//! Finding an opponent for a quick match, or in a room: asks the matchmaking
//! server for one, then connects to them directly.
//!
//! Most routers let a packet in only from where one was sent to before. So both
//! players send to each other at the same time, to every address that the other
//! may have. Of the ways that work, player 1 picks one, IPv6 before IPv4.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use toki_matchmaker::{
    Find, MAX_PACKET, Matched, Pass, Refusal, Room, ToClient, ToServer, Tried, socket,
};

use toki_sim::checksum::StateHasher;

use crate::connection::{Connection, tag};
use crate::mesh::Line;

/// Between two questions to the server, before its first answer and after.
pub(crate) const FIRST_ASK: Duration = Duration::from_millis(250);
const ASK: Duration = Duration::from_secs(1);
/// Silence after which the server counts as out of reach. It is asked on.
pub(crate) const NO_SERVER_AFTER: Duration = Duration::from_secs(4);

/// Between two probes of every address.
const PROBE: Duration = Duration::from_millis(50);
/// How long two players try to reach each other.
const CONNECT_WITHIN: Duration = Duration::from_secs(6);
/// How many answers a way needs before its ping counts.
const PROBES_WANTED: u32 = 4;
/// How long IPv6 may take longer than IPv4 to work.
const WAIT_FOR_V6: Duration = Duration::from_millis(500);
/// Addresses that are tried at most, with those the other player's packets
/// come from.
pub(crate) const MOST_WAYS: usize = 8;

/// What two players send on the way to a connection, after [`tag::PUNCH`] and
/// their secret, each with a number.
pub(crate) mod kind {
    /// The number comes back in an [`ECHO`].
    pub const PROBE: u8 = 0;
    pub const ECHO: u8 = 1;
    /// Player 1 picked this way.
    pub const PICK: u8 = 2;
    /// Player 1 found the ping too high. The number is the ping.
    pub const TOO_SLOW: u8 = 3;
}

/// How the search is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The server has not answered yet.
    Asking,
    Waiting,
    /// Others are searching, but with another version of the engine or the game.
    OnlyOtherBuilds,
    /// There is an opponent, and the two try to reach each other.
    Connecting,
    /// The server does not answer.
    NoServer,
    /// The server's address does not exist.
    BadAddress,
    /// The server is of another version, so it can't work.
    Outdated,
    /// The room has been closed, has no place left, or is in a battle.
    RoomGone,
    RoomFull,
    RoomBusy,
    /// The host of the room can't be reached from here.
    HostUnreachable,
}

impl Status {
    /// Whether the search has ended without an opponent.
    pub fn is_over(self) -> bool {
        matches!(
            self,
            Self::BadAddress
                | Self::Outdated
                | Self::RoomGone
                | Self::RoomFull
                | Self::RoomBusy
                | Self::HostUnreachable
        )
    }
}

/// Who will do as an opponent.
enum Wanted {
    Anyone,
    /// Whoever comes into this player's room.
    Guest(Room),
    /// The host of the room with this id.
    Host(u64, Pass),
}

/// Stands for everything that has to be the same for two players: this crate's
/// protocol, how the sim behaves, and `parts`, such as a checksum of the game
/// files.
pub fn build_number(parts: &[u64]) -> u64 {
    let own = [
        u64::from(crate::setup::PROTOCOL),
        crate::setup::sim_fingerprint(),
    ];
    let mut hash = StateHasher::default();
    for part in own.iter().chain(parts) {
        hash.write(&part.to_le_bytes());
    }
    hash.finish()
}

/// The socket for IPv4 or IPv6, and the server's side of it.
pub(crate) struct Family {
    pub socket: UdpSocket,
    /// `None` if the server has no address of this kind.
    pub server: Option<SocketAddr>,
    pub cookie: u64,
}

/// The way to the server.
pub(crate) struct Contact {
    /// The answer of the name service.
    resolved: Option<mpsc::Receiver<Vec<SocketAddr>>>,
    /// IPv6 first.
    pub families: Vec<Family>,
}

pub struct Search {
    contact: Contact,
    wanted: Wanted,
    find: Find,
    status: Status,
    started: Instant,
    last_ask: Option<Instant>,
    last_answer: Option<Instant>,
    punch: Option<Punch>,
}

impl Contact {
    /// `server` is `name:port` or `ip:port`. Fails if this machine can't open a
    /// socket at all.
    pub fn new(server: &str) -> std::io::Result<Self> {
        let everywhere = [
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        ];
        let mut families = Vec::new();
        let mut problem = None;
        for ip in everywhere {
            let open = || {
                let socket = socket::bind(SocketAddr::new(ip, 0))?;
                socket.set_nonblocking(true)?;
                Ok(socket)
            };
            match open() {
                Ok(socket) => families.push(Family {
                    socket,
                    server: None,
                    cookie: 0,
                }),
                Err(e) => problem = Some(e),
            }
        }
        if families.is_empty()
            && let Some(e) = problem
        {
            return Err(e);
        }

        // Asking for a name can take seconds.
        let (sender, resolved) = mpsc::channel();
        let name = server.to_owned();
        std::thread::spawn(move || {
            let found = name.to_socket_addrs();
            let found = found.inspect_err(|e| log::warn!("matchmaking: {name}: {e}"));
            let _ = sender.send(found.map(Iterator::collect).unwrap_or_default());
        });
        Ok(Self {
            resolved: Some(resolved),
            families,
        })
    }

    /// Whether the server's address is known yet.
    pub fn is_known(&self) -> bool {
        self.resolved.is_none()
    }

    /// Takes in the server's address once it is there. Says whether it turned
    /// out that there is none.
    pub fn note_server(&mut self) -> bool {
        let Some(answer) = self.resolved.as_ref().and_then(|r| r.try_recv().ok()) else {
            return false;
        };
        self.resolved = None;
        for family in &mut self.families {
            let is_v6 = (family.socket.local_addr()).is_ok_and(|a| a.is_ipv6());
            family.server = answer.iter().find(|a| a.is_ipv6() == is_v6).copied();
        }
        self.families.iter().all(|f| f.server.is_none())
    }
}

impl Search {
    /// Starts to search for a quick match. `server` is `name:port` or
    /// `ip:port`. Fails if this machine can't open a socket at all.
    pub fn new(server: &str, build: u64) -> std::io::Result<Self> {
        Self::over(server, build, Wanted::Anyone)
    }

    /// Opens a room, and waits for somebody to come in.
    pub fn host(server: &str, build: u64, room: Room) -> std::io::Result<Self> {
        Self::over(server, build, Wanted::Guest(room))
    }

    /// How it stands in the room now.
    pub(crate) fn set_room(&mut self, room: Room) {
        self.wanted = Wanted::Guest(room);
    }

    /// Goes into the room with this id, which is from the list.
    pub fn join(server: &str, build: u64, room: u64, pass: Pass) -> std::io::Result<Self> {
        Self::over(server, build, Wanted::Host(room, pass))
    }

    fn over(server: &str, build: u64, wanted: Wanted) -> std::io::Result<Self> {
        let contact = Contact::new(server)?;
        let mut find = Find {
            ticket: random(),
            cookie: 0,
            build,
            local_v4: None,
            local_v6: None,
            attempt: 0,
            tried: None,
        };
        for family in &contact.families {
            match local_address(&family.socket) {
                Some(SocketAddr::V4(address)) => find.local_v4 = Some(address),
                Some(SocketAddr::V6(address)) => find.local_v6 = Some(address),
                None => {}
            }
        }
        Ok(Self {
            contact,
            wanted,
            find,
            status: Status::Asking,
            started: Instant::now(),
            last_ask: None,
            last_answer: None,
            punch: None,
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// Call every frame, until it returns the way to somebody.
    pub fn update(&mut self) -> Option<Found> {
        if self.contact.note_server() {
            self.status = Status::BadAddress;
        }
        if let Some(found) = self.receive() {
            return Some(found);
        }
        if self.punch.is_some() {
            return self.connect();
        }
        self.ask();
        None
    }

    fn ask(&mut self) {
        let interval = if self.last_answer.is_some() {
            ASK
        } else {
            FIRST_ASK
        };
        if !self.contact.is_known()
            || self.status.is_over()
            || self.last_ask.is_some_and(|t| t.elapsed() < interval)
        {
            return;
        }
        self.last_ask = Some(Instant::now());
        if self.last_answer.unwrap_or(self.started).elapsed() >= NO_SERVER_AFTER {
            self.status = Status::NoServer;
        }
        for index in 0..self.contact.families.len() {
            self.ask_over(index);
        }
    }

    fn ask_over(&self, index: usize) {
        let family = &self.contact.families[index];
        let find = Find {
            cookie: family.cookie,
            ..self.find.clone()
        };
        family.tell_server(&match &self.wanted {
            Wanted::Anyone => ToServer::Find(find),
            Wanted::Guest(room) => ToServer::Host {
                find,
                room: room.clone(),
            },
            &Wanted::Host(room, pass) => ToServer::Join { find, room, pass },
        });
    }

    fn receive(&mut self) -> Option<Found> {
        let mut buffer = [0; MAX_PACKET];
        for index in 0..self.contact.families.len() {
            while let Some((from, packet)) =
                socket::receive(&self.contact.families[index].socket, &mut buffer)
            {
                if self.contact.families[index].server == Some(from)
                    && let Some(message) = ToClient::decode(packet)
                {
                    self.note_answer(index, message);
                    continue;
                }
                if let Some(punch) = &mut self.punch
                    && punch.receive(&self.contact.families[index].socket, index, from, packet)
                {
                    let punch = self.punch.take()?;
                    return self.finish(index, from, &punch);
                }
            }
        }
        None
    }

    fn note_answer(&mut self, index: usize, message: ToClient) {
        self.last_answer = Some(Instant::now());
        if self.punch.is_some() || self.status.is_over() {
            return;
        }
        match message {
            ToClient::Outdated { protocol } => {
                log::error!(
                    "matchmaking: the server speaks protocol {protocol}, this game {}",
                    toki_matchmaker::PROTOCOL
                );
                self.status = Status::Outdated;
            }
            ToClient::Challenge { cookie } => {
                self.contact.families[index].cookie = cookie;
                self.ask_over(index);
            }
            ToClient::Waiting { only_other_builds } => {
                self.status = match only_other_builds {
                    true => Status::OnlyOtherBuilds,
                    false => Status::Waiting,
                };
            }
            ToClient::Matched(matched)
                if matched.attempt == self.find.attempt && matched.player < 2 =>
            {
                log::info!(
                    "matchmaking: found somebody; trying {}",
                    list(&matched.addresses)
                );
                self.status = Status::Connecting;
                self.punch = Some(Punch::new(matched));
            }
            ToClient::NoRoom(refusal) => {
                self.status = match refusal {
                    Refusal::Gone => Status::RoomGone,
                    Refusal::Full => Status::RoomFull,
                    Refusal::Busy => Status::RoomBusy,
                };
            }
            ToClient::Matched(_) | ToClient::Rooms(_) | ToClient::OldRooms => {}
        }
    }

    /// Goes on trying to reach the opponent.
    fn connect(&mut self) -> Option<Found> {
        let punch = self.punch.as_mut()?;
        let tried = punch.update(&self.contact.families)?;
        log::info!("matchmaking: that did not work out ({tried:?})");
        self.punch = None;
        if matches!(self.wanted, Wanted::Host(..)) {
            self.status = Status::HostUnreachable;
            return None;
        }
        self.find.attempt = self.find.attempt.wrapping_add(1);
        self.find.tried = Some(tried);
        self.status = Status::Waiting;
        self.last_ask = None;
        None
    }

    fn finish(&self, index: usize, peer: SocketAddr, punch: &Punch) -> Option<Found> {
        let socket = copy(&self.contact.families[index].socket)?;
        let families = self.contact.families.iter();
        let lines = families.filter_map(|family| {
            Some(Line {
                socket: copy(&family.socket)?,
                server: family.server,
            })
        });
        // The one that works comes first.
        let mut addresses = vec![peer];
        let proven = punch.ways.iter().filter(|way| way.is_proven);
        let known = proven.map(|way| way.address);
        for address in known.chain(punch.matched.addresses.iter().copied()) {
            if !addresses.contains(&address) && addresses.len() < MOST_WAYS {
                addresses.push(address);
            }
        }
        log::info!("matchmaking: connected to {peer}");
        Some(Found {
            socket,
            peer,
            player: usize::from(punch.matched.player),
            seed: punch.matched.seed,
            build: self.find.build,
            lines: lines.collect(),
            addresses,
            local_v4: self.find.local_v4,
        })
    }
}

fn copy(socket: &UdpSocket) -> Option<UdpSocket> {
    let copy = socket.try_clone();
    copy.inspect_err(|e| log::error!("matchmaking: {e}")).ok()
}

/// The way to somebody that works.
pub struct Found {
    pub(crate) socket: UdpSocket,
    pub(crate) peer: SocketAddr,
    player: usize,
    seed: u32,
    build: u64,
    /// All sockets of this machine that the server knows.
    pub(crate) lines: Vec<Line>,
    /// Where the other player may be reached, also by others.
    pub(crate) addresses: Vec<SocketAddr>,
    /// Where this machine is in its own network.
    pub(crate) local_v4: Option<SocketAddrV4>,
}

impl Found {
    /// The connection for a quick match.
    pub fn connect(self) -> Connection {
        Connection::found(self.socket, self.peer, self.player, self.seed, self.build)
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        // After a match, the server has nothing left to forget.
        if self.status == Status::Connecting {
            return;
        }
        for family in &self.contact.families {
            family.tell_server(&ToServer::Cancel {
                ticket: self.find.ticket,
                cookie: family.cookie,
            });
        }
    }
}

impl Family {
    pub fn tell_server(&self, message: &ToServer) {
        if let Some(server) = self.server
            && let Err(e) = self.socket.send_to(&message.encode(), server)
        {
            log::debug!("UDP send to {server}: {e}");
        }
    }
}

/// A way to the other player.
struct Way {
    family: usize,
    address: SocketAddr,
    /// The other player's packets come from there.
    is_proven: bool,
    echoes: u32,
    /// The lowest so far, in milliseconds.
    ping: u32,
}

pub(crate) fn punch_packet(secret: u128, kind: u8, number: u32) -> Vec<u8> {
    let mut packet = vec![tag::PUNCH];
    packet.extend(secret.to_le_bytes());
    packet.push(kind);
    packet.extend(number.to_le_bytes());
    packet
}

/// The kind and the number of a packet with the right secret.
pub(crate) fn read_punch(secret: u128, packet: &[u8]) -> Option<(u8, u32)> {
    let rest = packet.strip_prefix(&[tag::PUNCH])?;
    let rest = rest.strip_prefix(&secret.to_le_bytes())?;
    let (&kind, number) = rest.split_first()?;
    Some((kind, u32::from_le_bytes(number.try_into().ok()?)))
}

/// Two players trying to reach each other.
struct Punch {
    matched: Matched,
    started: Instant,
    last_probe: Option<Instant>,
    ways: Vec<Way>,
    /// Since when any way works.
    works_since: Option<Instant>,
    /// Player 1's choice, which player 2 has yet to confirm.
    picked: Option<usize>,
    failed: Option<Tried>,
}

impl Punch {
    fn new(matched: Matched) -> Self {
        Self {
            matched,
            started: Instant::now(),
            last_probe: None,
            ways: Vec::new(),
            works_since: None,
            picked: None,
            failed: None,
        }
    }

    fn send(&self, socket: &UdpSocket, to: SocketAddr, kind: u8, number: u32) {
        let packet = punch_packet(self.matched.secret, kind, number);
        if let Err(e) = socket.send_to(&packet, to) {
            log::debug!("UDP send to {to}: {e}");
        }
    }

    fn way(&mut self, family: usize, address: SocketAddr) -> Option<&mut Way> {
        let at = self.ways.iter().position(|w| w.address == address);
        if at.is_none() && self.ways.len() < MOST_WAYS {
            self.ways.push(Way {
                family,
                address,
                is_proven: false,
                echoes: 0,
                ping: u32::MAX,
            });
            return self.ways.last_mut();
        }
        self.ways.get_mut(at?)
    }

    /// Takes in a packet that did not come from the server. Says whether the
    /// two are connected, over the way that it came.
    fn receive(
        &mut self,
        socket: &UdpSocket,
        family: usize,
        from: SocketAddr,
        packet: &[u8],
    ) -> bool {
        // Player 2 has got the choice and goes on with the connection.
        if let Some(way) = self.picked.map(|i| &self.ways[i])
            && way.address == from
            && matches!(packet.first(), Some(&(tag::STATE | tag::GUEST)))
        {
            return true;
        }
        let Some((kind, number)) = read_punch(self.matched.secret, packet) else {
            return false;
        };
        match kind {
            kind::PROBE => {
                self.send(socket, from, kind::ECHO, number);
                // The router of the other player may use another port than the
                // server saw.
                if let Some(way) = self.way(family, from) {
                    way.is_proven = true;
                }
            }
            kind::ECHO => {
                let ping = self.clock().saturating_sub(number);
                if let Some(way) = self.way(family, from) {
                    way.is_proven = true;
                    way.echoes += 1;
                    way.ping = way.ping.min(ping);
                    self.works_since.get_or_insert_with(Instant::now);
                }
            }
            kind::PICK => return self.matched.player == 1,
            kind::TOO_SLOW if self.matched.player == 1 => {
                self.failed = Some(Tried::TooSlow(number.min(u32::from(u16::MAX)) as u16));
            }
            _ => {}
        }
        false
    }

    /// Milliseconds since the start.
    fn clock(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    /// Sends the next packets if it is time. Returns why it failed, once it
    /// has.
    fn update(&mut self, families: &[Family]) -> Option<Tried> {
        if self.last_probe.is_none() {
            for address in self.matched.addresses.clone() {
                let is_same = |f: &Family| {
                    (f.socket.local_addr()).is_ok_and(|a| a.is_ipv4() == address.is_ipv4())
                };
                if let Some(family) = families.iter().position(is_same) {
                    self.way(family, address);
                }
            }
        }
        if self.failed.is_some() {
            return self.failed;
        }
        if self.started.elapsed() >= CONNECT_WITHIN {
            return Some(Tried::Unreachable);
        }
        if self.last_probe.is_some_and(|t| t.elapsed() < PROBE) {
            return None;
        }
        self.last_probe = Some(Instant::now());
        let clock = self.clock();
        for way in &self.ways {
            let socket = &families[way.family].socket;
            self.send(socket, way.address, kind::PROBE, clock);
        }
        if self.matched.player == 1 {
            return None;
        }
        if self.picked.is_none() {
            match self.pick() {
                Some(Ok(way)) => self.picked = Some(way),
                Some(Err(ping)) => {
                    for way in self.ways.iter().filter(|w| w.echoes > 0) {
                        for _ in 0..3 {
                            let socket = &families[way.family].socket;
                            self.send(socket, way.address, kind::TOO_SLOW, ping.into());
                        }
                    }
                    return Some(Tried::TooSlow(ping));
                }
                None => {}
            }
        }
        if let Some(way) = self.picked.map(|i| &self.ways[i]) {
            let socket = &families[way.family].socket;
            self.send(socket, way.address, kind::PICK, 0);
        }
        None
    }

    /// The way to use, or the lowest ping if that is too high. `None` if it is
    /// too early to say.
    fn pick(&self) -> Option<Result<usize, u16>> {
        let limit = u32::from(self.matched.max_ping);
        let best = |is_wanted: fn(&Way) -> bool| {
            let ways = self.ways.iter().enumerate();
            let known = ways.filter(|(_, w)| w.echoes >= PROBES_WANTED && is_wanted(w));
            known.min_by_key(|(_, w)| w.ping)
        };
        if let Some((index, way)) = best(|w| w.address.is_ipv6())
            && way.ping <= limit
        {
            return Some(Ok(index));
        }
        if self.works_since?.elapsed() < WAIT_FOR_V6 {
            return None;
        }
        let (index, way) = best(|_| true)?;
        Some(if way.ping <= limit {
            Ok(index)
        } else {
            Err(way.ping.min(u32::from(u16::MAX)) as u16)
        })
    }
}

/// The address of a socket within this machine's own network. Nothing is sent:
/// connecting a UDP socket only has the system look up the way out.
fn local_address(socket: &UdpSocket) -> Option<SocketAddr> {
    let port = socket.local_addr().ok()?.port();
    let (any, outside): (IpAddr, IpAddr) = match socket.local_addr().ok()? {
        SocketAddr::V4(_) => (
            Ipv4Addr::UNSPECIFIED.into(),
            Ipv4Addr::new(192, 0, 2, 1).into(),
        ),
        SocketAddr::V6(_) => (
            Ipv6Addr::UNSPECIFIED.into(),
            // One that routers know. The one for examples may have no way.
            Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888).into(),
        ),
    };
    let probe = UdpSocket::bind((any, 0)).ok()?;
    probe.connect((outside, 53)).ok()?;
    let ip = probe.local_addr().ok()?.ip();
    Some(SocketAddr::new(ip, port))
}

pub(crate) fn random() -> u128 {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    u128::from_le_bytes(bytes)
}

fn list(addresses: &[SocketAddr]) -> String {
    let all: Vec<_> = addresses.iter().map(SocketAddr::to_string).collect();
    all.join(", ")
}
