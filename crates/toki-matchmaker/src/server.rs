//! Who is searching, and who goes with whom. This part has no sockets and no
//! clock of its own; `main.rs` gives it both.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use crate::message::{
    Filter, Find, ListedRoom, Matched, Pass, ROOMS_PER_PAGE, Refusal, Room, RoomList, ToClient,
    ToServer, Tried,
};

/// A player who says nothing for this long is gone. The game asks once a second.
const GONE_AFTER: Duration = Duration::from_secs(6);
/// The same for players who were matched, who stop asking. Then nobody can ask
/// for a match again whose packet got lost.
const MATCH_KEPT: Duration = Duration::from_secs(30);
/// How long a room stays although its host does not ask, because they are
/// letting somebody in. After that, the host asks again for the next one.
const ROOM_KEPT: Duration = Duration::from_secs(10);
/// How long a new player waits before a match, so that both the IPv4 and the
/// IPv6 address are known.
const SETTLE: Duration = Duration::from_millis(700);

/// The highest ping that a player gets at first, how much it rises for each
/// second of waiting, and where that ends. In milliseconds.
const FIRST_PING: u64 = 80;
const PING_PER_SECOND: u64 = 8;
const LAST_PING: u64 = 280;

/// Players at once, in total and from one address. A few can share a router.
const MOST_PLAYERS: usize = 10_000;
const MOST_PER_ADDRESS: usize = 16;

/// A cookie is good for one to two of these.
const COOKIE_SECONDS: u64 = 60;

/// Whom a player looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wanted {
    /// Anybody who looks for anybody, for a quick match.
    Anyone,
    /// Whoever comes into this room of the player's own.
    Guest(Room),
    /// Who opened the room with this id.
    Host(u64, Pass),
}

struct Player {
    build: u64,
    wanted: Wanted,
    /// Where the packets of each kind come from, as seen from here.
    v4: Option<SocketAddr>,
    v6: Option<SocketAddr>,
    find: Find,
    /// Since when this player waits. A failed attempt does not start it over.
    since: Instant,
    last_heard: Instant,
    /// The match this player was sent into, and with whom.
    matched: Option<(u128, Matched)>,
    /// Those that did not work out.
    tried: HashMap<u128, Tried>,
}

/// The state of the server.
pub struct Server {
    started: Instant,
    /// Makes the cookies. Nobody else knows its keys.
    cookies: RandomState,
    players: HashMap<u128, Player>,
    /// The rooms by their ids, and since when they are there.
    rooms: HashMap<u64, Instant>,
}

impl Server {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            cookies: RandomState::new(),
            players: HashMap::new(),
            rooms: HashMap::new(),
        }
    }

    /// Players who are looking for an opponent.
    pub fn waiting(&self) -> usize {
        let waiting = self.players.values().filter(|p| p.matched.is_none());
        waiting.count()
    }

    fn cookie(&self, address: SocketAddr, window: u64) -> u64 {
        // 0 stands for no cookie.
        self.cookies.hash_one((address, window)).max(1)
    }

    /// The number by which others know a room. If they had its secret, they
    /// could pass theirs off as it.
    fn room_id(&self, room: &Room) -> u64 {
        self.cookies.hash_one(("room", room.secret))
    }

    fn window(&self, now: Instant) -> u64 {
        // Starts at 1, so that there is always one before it.
        1 + (now - self.started).as_secs() / COOKIE_SECONDS
    }

    /// Takes in a packet, and returns the answer to the one who sent it.
    pub fn receive(&mut self, now: Instant, from: SocketAddr, packet: &[u8]) -> Option<ToClient> {
        let message = match ToServer::decode(packet)? {
            Ok(message) => message,
            Err(_) => {
                return Some(ToClient::Outdated {
                    protocol: crate::PROTOCOL,
                });
            }
        };
        let cookie = match &message {
            ToServer::Find(find) | ToServer::Host { find, .. } | ToServer::Join { find, .. } => {
                find.cookie
            }
            ToServer::Cancel { cookie, .. } | ToServer::List { cookie, .. } => *cookie,
            ToServer::OldHost | ToServer::OldList => return None,
        };
        let window = self.window(now);
        if ![window, window - 1]
            .iter()
            .any(|&w| self.cookie(from, w) == cookie)
        {
            return Some(ToClient::Challenge {
                cookie: self.cookie(from, window),
            });
        }
        match message {
            ToServer::Find(find) => self.find(now, from, find, Wanted::Anyone),
            ToServer::Host { find, room } if room.is_sound() => {
                let id = self.room_id(&room);
                self.rooms.entry(id).or_insert(now);
                self.find(now, from, find, Wanted::Guest(room))
            }
            ToServer::Host { .. } | ToServer::OldHost | ToServer::OldList => None,
            ToServer::Join { find, room, pass } => {
                self.find(now, from, find, Wanted::Host(room, pass))
            }
            ToServer::List {
                build,
                filter,
                first,
                ..
            } => Some(ToClient::Rooms(self.rooms(now, build, &filter, first))),
            ToServer::Cancel { ticket, .. } => {
                let gone = self.players.remove(&ticket)?;
                if let Wanted::Guest(room) = gone.wanted {
                    // So are the searches that let somebody in just now.
                    self.players.retain(|_, player| match &player.wanted {
                        Wanted::Guest(other) => other.secret != room.secret,
                        _ => true,
                    });
                }
                None
            }
        }
    }

    /// The rooms that there are, by their ids. While a host lets somebody in,
    /// there can be two searches for one room; then the open one counts.
    fn open_rooms(&self, now: Instant) -> HashMap<u64, (&Player, &Room)> {
        let mut rooms = HashMap::new();
        for player in self.players.values() {
            let Wanted::Guest(room) = &player.wanted else {
                continue;
            };
            let is_open = player.matched.is_none();
            if is_open || now - player.last_heard < ROOM_KEPT {
                let known = rooms.entry(self.room_id(room)).or_insert((player, room));
                if is_open {
                    *known = (player, room);
                }
            }
        }
        rooms
    }

    /// A page of the rooms that wait for somebody.
    fn rooms(&self, now: Instant, build: u64, filter: &Filter, first: u16) -> RoomList {
        let since = |id: &u64| self.rooms.get(id).copied().unwrap_or(now);
        let fitting = (self.open_rooms(now).into_iter())
            .filter(|(id, (_, room))| filter.fits(room) && now - since(id) >= SETTLE);
        let (mut own, others): (Vec<_>, Vec<_>) = fitting.partition(|(_, (p, _))| p.build == build);
        let only_other_builds = own.is_empty() && !others.is_empty();
        own.sort_unstable_by_key(|(id, _)| (since(id), *id));
        let page = own.iter().skip(first.into()).take(ROOMS_PER_PAGE);
        RoomList {
            first,
            total: own.len().min(u16::MAX.into()) as u16,
            rooms: page
                .map(|(id, (_, room))| ListedRoom {
                    id: *id,
                    name: room.name.clone(),
                    settings: room.settings,
                    members: room.members,
                })
                .collect(),
            only_other_builds,
        }
    }

    /// What to tell a player who waits.
    fn waiting_for(&self, now: Instant, ticket: u128) -> ToClient {
        let player = &self.players[&ticket];
        let mut only_other_builds = false;
        match player.wanted {
            Wanted::Anyone => {
                let mut others = (self.players.iter())
                    .filter(|(t, p)| {
                        **t != ticket && p.matched.is_none() && p.wanted == Wanted::Anyone
                    })
                    .map(|(_, p)| p.build == player.build)
                    .peekable();
                only_other_builds = others.peek().is_some() && !others.any(|is_same| is_same);
            }
            Wanted::Guest(_) => {}
            Wanted::Host(id, pass) => {
                let rooms = self.open_rooms(now);
                let room = rooms.get(&id).filter(|(p, _)| p.build == player.build);
                let refusal = match room {
                    Some((_, room)) if room.takes(pass) => match room.is_busy {
                        true => Some(Refusal::Busy),
                        false => (!room.has_place(pass)).then_some(Refusal::Full),
                    },
                    _ => Some(Refusal::Gone),
                };
                if let Some(refusal) = refusal {
                    return ToClient::NoRoom(refusal);
                }
            }
        }
        ToClient::Waiting { only_other_builds }
    }

    fn find(
        &mut self,
        now: Instant,
        from: SocketAddr,
        find: Find,
        wanted: Wanted,
    ) -> Option<ToClient> {
        let ticket = find.ticket;
        if !self.players.contains_key(&ticket) {
            let is_same = |p: &&Player| [p.v4, p.v6].iter().flatten().any(|a| a.ip() == from.ip());
            let from_there = self.players.values().filter(is_same).count();
            if self.players.len() >= MOST_PLAYERS || from_there >= MOST_PER_ADDRESS {
                return None;
            }
        }
        let player = self.players.entry(ticket).or_insert_with(|| Player {
            build: find.build,
            wanted: wanted.clone(),
            v4: None,
            v6: None,
            find: find.clone(),
            since: now,
            last_heard: now,
            matched: None,
            tried: HashMap::new(),
        });
        player.last_heard = now;
        // How it stands in a room can change.
        player.wanted = wanted;
        match from {
            SocketAddr::V4(_) => player.v4 = Some(from),
            SocketAddr::V6(_) => player.v6 = Some(from),
        }
        if let Some((other, matched)) = &player.matched {
            if find.attempt <= matched.attempt {
                // The packet about it got lost.
                return Some(ToClient::Matched(matched.clone()));
            }
            // It did not work out, so both look on.
            let tried = find.tried.unwrap_or(Tried::Unreachable);
            player.tried.insert(*other, tried);
            player.matched = None;
        }
        if find.attempt >= player.find.attempt {
            player.find = find;
        }
        Some(self.waiting_for(now, ticket))
    }

    /// Call a few times per second. Forgets who is gone, and returns whom to
    /// tell about a new match.
    pub fn update(&mut self, now: Instant) -> Vec<(SocketAddr, ToClient)> {
        self.players.retain(|_, player| {
            let limit = match player.matched {
                Some(_) => MATCH_KEPT,
                None => GONE_AFTER,
            };
            now - player.last_heard < limit
        });
        if !self.rooms.is_empty() {
            let open: HashSet<u64> = self.open_rooms(now).into_keys().collect();
            self.rooms.retain(|id, _| open.contains(id));
        }

        let mut waiting: Vec<_> = (self.players.iter())
            .filter(|(_, p)| p.matched.is_none() && now - p.since >= SETTLE)
            .map(|(ticket, p)| (p.since, *ticket))
            .collect();
        // Whoever waits the longest chooses first.
        waiting.sort_unstable();
        let mut packets = Vec::new();
        while !waiting.is_empty() {
            let (_, first) = waiting.remove(0);
            let fitting = |&(_, second): &(Instant, u128)| self.do_fit(now, first, second);
            let Some(at) = waiting.iter().position(fitting) else {
                continue;
            };
            let (_, second) = waiting.remove(at);
            // The host of a room is always player 1.
            let pair = match self.players[&first].wanted {
                Wanted::Host(..) => [second, first],
                _ => [first, second],
            };
            packets.extend(self.introduce(now, pair));
        }
        packets
    }

    /// The ping that the two may have by now. The longer one waited, the more
    /// it takes. A room was chosen by hand, so there any will do.
    fn max_ping(&self, now: Instant, players: [u128; 2]) -> u16 {
        if self.players[&players[0]].wanted != Wanted::Anyone {
            return u16::MAX;
        }
        let waited = players.map(|ticket| (now - self.players[&ticket].since).as_secs());
        let ping = FIRST_PING + PING_PER_SECOND * waited[0].max(waited[1]);
        ping.min(LAST_PING) as u16
    }

    fn do_fit(&self, now: Instant, first: u128, second: u128) -> bool {
        let [a, b] = [&self.players[&first], &self.players[&second]];
        let limit = self.max_ping(now, [first, second]);
        let is_open = |tried: Option<&Tried>| match tried {
            None => true,
            Some(Tried::Unreachable) => false,
            Some(Tried::TooSlow(ping)) => *ping <= limit,
        };
        let lets_in = |room: &Room, id: u64, pass: Pass| {
            self.room_id(room) == id && room.takes(pass) && room.has_place(pass) && !room.is_busy
        };
        let do_want = match (&a.wanted, &b.wanted) {
            (Wanted::Anyone, Wanted::Anyone) => true,
            (Wanted::Guest(room), &Wanted::Host(id, pass))
            | (&Wanted::Host(id, pass), Wanted::Guest(room)) => lets_in(room, id, pass),
            _ => false,
        };
        do_want
            && a.build == b.build
            && is_open(a.tried.get(&second))
            && is_open(b.tried.get(&first))
            && !addresses(a, b).is_empty()
            && !addresses(b, a).is_empty()
    }

    fn introduce(&mut self, now: Instant, tickets: [u128; 2]) -> Vec<(SocketAddr, ToClient)> {
        let mut random = [0; 20];
        if let Err(e) = getrandom::fill(&mut random) {
            log::error!("no random numbers: {e}");
            return Vec::new();
        }
        let (secret, seed) = random.split_at(16);
        let secret = u128::from_le_bytes(secret.try_into().expect("16 bytes"));
        let seed = u32::from_le_bytes(seed.try_into().expect("4 bytes"));
        let max_ping = self.max_ping(now, tickets);
        let known = {
            let [a, b] = tickets.map(|ticket| &self.players[&ticket]);
            [addresses(b, a), addresses(a, b)]
        };
        let mut packets = Vec::new();
        for (player, addresses) in known.into_iter().enumerate() {
            let other = tickets[1 - player];
            let Some(this) = self.players.get_mut(&tickets[player]) else {
                continue;
            };
            let matched = Matched {
                attempt: this.find.attempt,
                secret,
                player: player as u8,
                seed,
                addresses,
                max_ping,
            };
            this.matched = Some((other, matched.clone()));
            let message = ToClient::Matched(matched);
            let places = [this.v6, this.v4].into_iter().flatten();
            packets.extend(places.map(|to| (to, message.clone())));
        }
        packets
    }
}

/// Where `other` can reach `player`. IPv6 comes first.
fn addresses(player: &Player, other: &Player) -> Vec<SocketAddr> {
    let is_public_v6 =
        |ip: IpAddr| matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xe000 == 0x2000);
    // Within the server's own network, it can't see the address that others
    // need.
    let is_near = |address: SocketAddr| match address.ip() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(_) => !is_public_v6(address.ip()),
    };
    let mut found = Vec::new();
    // This one the player says without proof, so only a public address counts.
    if player.v6.is_none_or(is_near)
        && let Some(local) = player.find.local_v6.map(SocketAddr::V6)
        && is_public_v6(local.ip())
        && local.port() != 0
    {
        found.push(local);
    }
    found.extend(player.v6);
    // Behind the same router, the way over the public address often fails. Others
    // have no use for this one, and need not know it.
    let is_same_network = match (player.v4, other.v4) {
        (Some(a), Some(b)) => a.ip() == b.ip() || is_near(a) || is_near(b),
        _ => false,
    };
    if is_same_network
        && let Some(local) = player.find.local_v4
        && local.ip().is_private()
        && local.port() != 0
    {
        found.push(SocketAddr::V4(local));
    }
    found.extend(player.v4);
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RoomSettings, Sought};

    struct Game {
        find: Find,
        address: SocketAddr,
        wanted: Wanted,
    }

    fn game(ticket: u128, address: &str) -> Game {
        Game {
            find: Find {
                ticket,
                cookie: 0,
                build: 1,
                local_v4: None,
                local_v6: None,
                attempt: 0,
                tried: None,
            },
            address: address.parse().unwrap(),
            wanted: Wanted::Anyone,
        }
    }

    impl Game {
        /// Asks, with the cookie it gets on the way.
        fn ask(&mut self, server: &mut Server, now: Instant) -> Option<ToClient> {
            let wanted = self.wanted.clone();
            let mut send = |find: &Find| {
                let find = find.clone();
                let packet = match wanted.clone() {
                    Wanted::Anyone => ToServer::Find(find),
                    Wanted::Guest(room) => ToServer::Host { find, room },
                    Wanted::Host(room, pass) => ToServer::Join { find, room, pass },
                };
                let packet = packet.encode();
                server.receive(now, self.address, &packet)
            };
            match send(&self.find) {
                Some(ToClient::Challenge { cookie }) => {
                    self.find.cookie = cookie;
                    send(&self.find)
                }
                answer => answer,
            }
        }
    }

    fn matched(packets: &[(SocketAddr, ToClient)], game: &Game) -> Option<Matched> {
        packets.iter().find_map(|(to, message)| match message {
            ToClient::Matched(m) if *to == game.address => Some(m.clone()),
            _ => None,
        })
    }

    const WAITING: Option<ToClient> = Some(ToClient::Waiting {
        only_other_builds: false,
    });

    #[test]
    fn two_players_get_each_others_address() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        let mut b = game(2, "198.51.100.2:2000");
        assert_eq!(a.ask(&mut server, now), WAITING);
        now += SETTLE;
        assert!(server.update(now).is_empty());
        assert_eq!(b.ask(&mut server, now), WAITING);
        // It may still have an IPv6 address to tell about.
        assert!(server.update(now).is_empty());
        now += SETTLE;
        let packets = server.update(now);
        let [for_a, for_b] = [&a, &b].map(|game| matched(&packets, game).unwrap());
        assert_eq!(for_a.addresses, [b.address]);
        assert_eq!(for_b.addresses, [a.address]);
        assert_eq!((for_a.player, for_b.player), (0, 1));
        assert_eq!((for_a.secret, for_a.seed), (for_b.secret, for_b.seed));
        assert_eq!(server.waiting(), 0);
        // Whoever missed it is told again.
        assert_eq!(a.ask(&mut server, now), Some(ToClient::Matched(for_a)));
        assert!(server.update(now).is_empty());
    }

    #[test]
    fn nobody_gets_in_from_an_address_that_is_not_theirs() {
        let now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        a.ask(&mut server, now);
        let packet = ToServer::Find(Find {
            ticket: 5,
            ..a.find.clone()
        });
        let other = "203.0.113.9:1000".parse().unwrap();
        let answer = server.receive(now, other, &packet.encode());
        assert!(matches!(answer, Some(ToClient::Challenge { .. })));
        let answer = answer.unwrap().encode();
        assert!(answer.len() < packet.encode().len());
        assert_eq!(server.waiting(), 1);
        // Later the cookie is too old.
        let later = now + Duration::from_secs(3 * COOKIE_SECONDS);
        let packet = ToServer::Find(a.find.clone()).encode();
        let answer = server.receive(later, a.address, &packet);
        assert!(matches!(answer, Some(ToClient::Challenge { .. })));
    }

    #[test]
    fn other_builds_do_not_match() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        let mut b = game(2, "198.51.100.2:2000");
        b.find.build = 2;
        a.ask(&mut server, now);
        let only_others = Some(ToClient::Waiting {
            only_other_builds: true,
        });
        assert_eq!(b.ask(&mut server, now), only_others);
        now += SETTLE;
        assert!(server.update(now).is_empty());
        let mut c = game(3, "198.51.100.3:2000");
        assert_eq!(c.ask(&mut server, now), WAITING);
        now += SETTLE;
        assert_eq!(server.update(now).len(), 2);
    }

    /// Matches the two and returns the ping they may have.
    fn meet(server: &mut Server, now: Instant, games: [&mut Game; 2]) -> Option<u16> {
        let mut limit = None;
        for game in games {
            game.ask(server, now);
        }
        for (_, message) in server.update(now) {
            if let ToClient::Matched(m) = message {
                limit = Some(m.max_ping);
            }
        }
        limit
    }

    #[test]
    fn a_pair_that_cannot_connect_is_not_tried_again() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        let mut b = game(2, "198.51.100.2:2000");
        meet(&mut server, now, [&mut a, &mut b]);
        now += SETTLE;
        assert!(meet(&mut server, now, [&mut a, &mut b]).is_some());
        for game in [&mut a, &mut b] {
            game.find.attempt = 1;
            game.find.tried = Some(Tried::Unreachable);
        }
        for _ in 0..60 {
            now += Duration::from_secs(1);
            assert_eq!(meet(&mut server, now, [&mut a, &mut b]), None);
        }
        // Somebody else is still welcome.
        let mut c = game(3, "198.51.100.3:2000");
        c.ask(&mut server, now);
        now += SETTLE;
        assert_eq!(server.update(now).len(), 2);
    }

    #[test]
    fn a_slow_pair_is_tried_again_after_a_while() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        let mut b = game(2, "198.51.100.2:2000");
        meet(&mut server, now, [&mut a, &mut b]);
        now += SETTLE;
        assert_eq!(meet(&mut server, now, [&mut a, &mut b]), Some(80));
        for game in [&mut a, &mut b] {
            game.find.attempt = 1;
            game.find.tried = Some(Tried::TooSlow(150));
        }
        let mut seconds = 0;
        let limit = loop {
            now += Duration::from_secs(1);
            seconds += 1;
            assert!(seconds < 60);
            if let Some(limit) = meet(&mut server, now, [&mut a, &mut b]) {
                break limit;
            }
        };
        assert!((150..160).contains(&limit) && seconds > 5, "{limit}");
    }

    #[test]
    fn who_is_silent_or_cancels_is_forgotten() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        let mut b = game(2, "198.51.100.2:2000");
        a.ask(&mut server, now);
        now += GONE_AFTER;
        b.ask(&mut server, now);
        now += SETTLE;
        assert!(server.update(now).is_empty());
        assert_eq!(server.waiting(), 1);
        let cancel = ToServer::Cancel {
            ticket: 2,
            cookie: b.find.cookie,
        };
        server.receive(now, b.address, &cancel.encode());
        assert_eq!(server.waiting(), 0);
    }

    #[test]
    fn ipv6_comes_first_and_home_addresses_stay_at_home() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut a = game(1, "203.0.113.1:1000");
        a.find.local_v4 = Some("192.168.1.5:1000".parse().unwrap());
        a.ask(&mut server, now);
        // The same player over IPv6.
        let v4 = std::mem::replace(&mut a.address, "[2001:db8::1]:1001".parse().unwrap());
        a.ask(&mut server, now);
        assert_eq!(server.waiting(), 1);
        let mut stranger = game(2, "198.51.100.2:2000");
        // Says itself where it is, because the server saw no IPv6 of it.
        stranger.find.local_v6 = Some("[2001:db8::2]:2001".parse().unwrap());
        stranger.ask(&mut server, now);
        now += SETTLE;
        let packets = server.update(now);
        assert_eq!(packets.len(), 3);
        let for_stranger = matched(&packets, &stranger).unwrap();
        assert_eq!(for_stranger.addresses, [a.address, v4]);
        let for_a = matched(&packets, &a).unwrap();
        let v6 = SocketAddr::V6(stranger.find.local_v6.unwrap());
        assert_eq!(for_a.addresses, [v6, stranger.address]);

        let neighbours = ["203.0.113.7:1", "203.0.113.7:2"];
        let mut games = [5, 6].map(|i| game(i, neighbours[i as usize - 5]));
        games[0].find.local_v4 = Some("192.168.1.8:1".parse().unwrap());
        let [c, d] = &mut games;
        c.ask(&mut server, now);
        d.ask(&mut server, now);
        now += SETTLE;
        let for_d = matched(&server.update(now), d).unwrap();
        let home = SocketAddr::V4(c.find.local_v4.unwrap());
        assert_eq!(for_d.addresses, [home, c.address]);
    }

    fn room(name: &str) -> Room {
        Room {
            secret: name.bytes().map(u128::from).sum(),
            name: name.to_owned(),
            settings: RoomSettings::default(),
            key: 0,
            code: 0,
            members: 1,
            open: 1,
            reserved: 0,
            is_busy: false,
        }
    }

    /// One who opens a room.
    fn host(ticket: u128, address: &str, room: Room) -> Game {
        Game {
            wanted: Wanted::Guest(room),
            ..game(ticket, address)
        }
    }

    fn guest(ticket: u128, address: &str, room: u64) -> Game {
        Game {
            wanted: Wanted::Host(room, Pass::default()),
            ..game(ticket, address)
        }
    }

    /// The rooms that somebody with this build sees.
    fn list(server: &mut Server, now: Instant, build: u64, filter: Filter, first: u16) -> RoomList {
        let from = "198.51.100.77:77".parse().unwrap();
        let ask = |cookie| ToServer::List {
            cookie,
            build,
            filter,
            first,
        };
        let Some(ToClient::Challenge { cookie }) = server.receive(now, from, &ask(0).encode())
        else {
            panic!("rooms are only for those who are where they say");
        };
        match server.receive(now, from, &ask(cookie).encode()) {
            Some(ToClient::Rooms(rooms)) => rooms,
            other => panic!("{other:?}"),
        }
    }

    const NO_ROOM: Option<ToClient> = Some(ToClient::NoRoom(Refusal::Gone));

    #[test]
    fn a_guest_gets_into_the_room_that_they_chose() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut hosts = [("Ann", 1), ("Ben", 2)]
            .map(|(name, i)| host(i, &format!("203.0.113.{i}:1000"), room(name)));
        for host in &mut hosts {
            assert_eq!(host.ask(&mut server, now), WAITING);
            now += Duration::from_millis(10);
        }
        // Somebody after a quick match goes into no room.
        let mut other = game(3, "203.0.113.3:1000");
        assert_eq!(other.ask(&mut server, now), WAITING);
        now += SETTLE;
        assert!(server.update(now).is_empty());

        let listed = list(&mut server, now, 1, Filter::default(), 0);
        let names: Vec<_> = listed.rooms.iter().map(|room| &*room.name).collect();
        assert_eq!((names, listed.total), (vec!["Ann", "Ben"], 2));
        let id = listed.rooms[1].id;
        let mut late = guest(5, "198.51.100.5:2000", id);
        let mut guest = guest(4, "198.51.100.4:2000", id);
        assert_eq!(guest.ask(&mut server, now), WAITING);
        now += SETTLE;
        let packets = server.update(now);
        let [for_host, for_guest] =
            [&hosts[1], &guest].map(|game| matched(&packets, game).unwrap());
        assert_eq!(packets.len(), 2);
        assert_eq!((for_host.player, for_guest.player), (0, 1));
        assert_eq!(for_guest.addresses, [hosts[1].address]);
        assert_eq!(for_guest.max_ping, u16::MAX);

        // While the guest comes in, the room is still there, and others wait.
        let names = |server: &mut Server, now| {
            let rooms = list(server, now, 1, Filter::default(), 0).rooms;
            rooms.into_iter().map(|r| r.name).collect::<Vec<_>>()
        };
        assert_eq!(late.ask(&mut server, now), WAITING);
        assert_eq!(names(&mut server, now), ["Ann", "Ben"]);
        // The host asks for the next one, with the same room.
        let full = Room {
            members: 2,
            open: 0,
            ..room("Ben")
        };
        hosts[1] = host(12, "203.0.113.2:1001", full);
        assert_eq!(hosts[1].ask(&mut server, now), WAITING);
        let refused = |why| Some(ToClient::NoRoom(why));
        assert_eq!(late.ask(&mut server, now), refused(Refusal::Full));
        assert_eq!(names(&mut server, now), ["Ann"]);
        // The guest has left again.
        hosts[1].wanted = Wanted::Guest(room("Ben"));
        assert_eq!(hosts[1].ask(&mut server, now), WAITING);
        let listed = list(&mut server, now, 1, Filter::default(), 0);
        assert_eq!((listed.total, listed.rooms[1].id), (2, id));
        assert_eq!(late.ask(&mut server, now), WAITING);
        now += SETTLE;
        assert!(matched(&server.update(now), &late).is_some());
        // The two could not reach each other, so the host looks on.
        hosts[1].find.attempt = 1;
        hosts[1].find.tried = Some(Tried::Unreachable);
        assert_eq!(hosts[1].ask(&mut server, now), WAITING);
        assert!(server.update(now).is_empty());
        // Nobody comes in during a battle.
        hosts[1].wanted = Wanted::Guest(Room {
            is_busy: true,
            ..room("Ben")
        });
        hosts[1].ask(&mut server, now);
        let mut later = self::guest(6, "198.51.100.6:2000", id);
        assert_eq!(later.ask(&mut server, now), refused(Refusal::Busy));
        assert_eq!(names(&mut server, now), ["Ann"]);
    }

    /// Whoever has the code finds the room at once, and gets the places that
    /// are kept.
    #[test]
    fn a_code_opens_its_room() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let with = |open, reserved| Room {
            key: 9,
            code: 77,
            open,
            reserved,
            ..room("Ann")
        };
        let mut ann = host(1, "203.0.113.1:1000", with(0, 1));
        ann.ask(&mut server, now);
        host(2, "203.0.113.2:1000", room("Ben")).ask(&mut server, now);
        now += SETTLE;
        let find = |key, code| Filter {
            pass: Pass { key, code },
            policy: Some(6),
            ..Filter::default()
        };
        let found = list(&mut server, now, 1, find(0, 77), 0);
        assert_eq!((found.total, &*found.rooms[0].name), (1, "Ann"));
        let id = found.rooms[0].id;
        assert_eq!(list(&mut server, now, 1, find(0, 78), 0).total, 0);

        let enter = |server: &mut Server, key, code| {
            let mut guest = Game {
                wanted: Wanted::Host(id, Pass { key, code }),
                ..game(3, "198.51.100.4:2000")
            };
            let answer = guest.ask(server, now);
            let cancel = ToServer::Cancel {
                ticket: 3,
                cookie: guest.find.cookie,
            };
            server.receive(now, guest.address, &cancel.encode());
            answer
        };
        let refused = |why| Some(ToClient::NoRoom(why));
        // With the password only, the last place is not for them.
        assert_eq!(enter(&mut server, 9, 0), refused(Refusal::Full));
        assert_eq!(enter(&mut server, 0, 0), refused(Refusal::Gone));
        assert_eq!(enter(&mut server, 0, 78), refused(Refusal::Gone));
        assert_eq!(enter(&mut server, 0, 77), WAITING);
        // Once those are gone, a public one will do.
        ann.wanted = Wanted::Guest(with(1, 0));
        ann.ask(&mut server, now);
        assert_eq!(enter(&mut server, 0, 77), WAITING);
        ann.wanted = Wanted::Guest(with(0, 0));
        ann.ask(&mut server, now);
        assert_eq!(enter(&mut server, 0, 77), refused(Refusal::Full));
    }

    #[test]
    fn a_room_goes_with_its_host() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let mut ann = host(1, "203.0.113.1:1000", room("Ann"));
        ann.ask(&mut server, now);
        now += SETTLE;
        let id = list(&mut server, now, 1, Filter::default(), 0).rooms[0].id;
        let cancel = ToServer::Cancel {
            ticket: 1,
            cookie: ann.find.cookie,
        };
        server.receive(now, ann.address, &cancel.encode());
        let empty = RoomList::default();
        assert_eq!(list(&mut server, now, 1, Filter::default(), 0), empty);
        assert_eq!(
            guest(2, "198.51.100.2:1", id).ask(&mut server, now),
            NO_ROOM
        );
        // One without a name is none.
        let mut nameless = host(3, "203.0.113.3:1000", room(""));
        assert_eq!(nameless.ask(&mut server, now), None);
        assert_eq!(server.waiting(), 1);
    }

    #[test]
    fn a_password_hides_a_room() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        let secret = Room {
            key: 9,
            ..room("Ann")
        };
        host(1, "203.0.113.1:1000", secret).ask(&mut server, now);
        now += SETTLE;
        let open = Filter::default();
        assert!(list(&mut server, now, 1, open, 0).rooms.is_empty());
        let filter = Filter {
            pass: Pass { key: 9, code: 0 },
            ..open
        };
        let id = list(&mut server, now, 1, filter, 0).rooms[0].id;
        let mut guest = guest(2, "198.51.100.2:1", id);
        assert_eq!(guest.ask(&mut server, now), NO_ROOM);
        guest.find.ticket = 3;
        guest.wanted = Wanted::Host(id, Pass { key: 9, code: 0 });
        assert_eq!(guest.ask(&mut server, now), WAITING);
        now += SETTLE;
        assert!(matched(&server.update(now), &guest).is_some());
    }

    /// Whoever looks for a battle never hears of a quest, and the other way
    /// around, not even with an invite code.
    #[test]
    fn quests_and_battles_do_not_mix() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        for (i, quest) in [None, Some(3), Some(184)].into_iter().enumerate() {
            let teams = match quest {
                Some(_) => [3, 0, 0, 0, 0, 0],
                None => [1, 1, 0, 0, 0, 0],
            };
            let room = Room {
                code: 70 + i as u32,
                settings: RoomSettings {
                    quest,
                    teams,
                    ..RoomSettings::default()
                },
                ..room(&format!("Host {i}"))
            };
            host(i as u128, &format!("203.0.113.{i}:1000"), room).ask(&mut server, now);
            now += Duration::from_millis(1);
        }
        let mut quick = game(9, "203.0.113.9:1000");
        assert_eq!(quick.ask(&mut server, now), WAITING);
        now += SETTLE;
        assert!(server.update(now).is_empty());
        let mut names = |build, sought, code| {
            let filter = Filter {
                sought,
                pass: Pass { key: 0, code },
                ..Filter::default()
            };
            let found = list(&mut server, now, build, filter, 0);
            assert_eq!(usize::from(found.total), found.rooms.len());
            let names: Vec<_> = found.rooms.into_iter().map(|r| r.name).collect();
            (names.join(" "), found.only_other_builds)
        };
        for (sought, code, found) in [
            (Sought::Battles, 0, "Host 0"),
            (Sought::AnyQuest, 0, "Host 1 Host 2"),
            (Sought::Quest(184), 0, "Host 2"),
            (Sought::Quest(5), 0, ""),
            (Sought::Battles, 70, "Host 0"),
            (Sought::Battles, 71, ""),
            (Sought::AnyQuest, 71, "Host 1"),
            (Sought::AnyQuest, 70, ""),
            // A friend's code counts more than the chosen quest.
            (Sought::Quest(3), 72, "Host 2"),
        ] {
            assert_eq!(names(1, sought, code), (found.to_owned(), false));
        }
        // Neither do rooms of the other kind count as those of another version.
        assert_eq!(names(2, Sought::Quest(5), 0), (String::new(), false));
        assert_eq!(names(2, Sought::Quest(3), 0), (String::new(), true));
    }

    #[test]
    fn rooms_can_be_searched_and_come_in_pages() {
        let mut now = Instant::now();
        let mut server = Server::new(now);
        for i in 0..14 {
            let settings = RoomSettings {
                policy: (i % 7) as u8,
                is_unrestricted: i == 3,
                ..RoomSettings::default()
            };
            let room = Room {
                settings,
                ..room(&format!("Host {i}"))
            };
            host(i, &format!("203.0.113.{i}:1000"), room).ask(&mut server, now);
            now += Duration::from_millis(1);
        }
        now += SETTLE;
        let all = Filter::default();
        let sizes = [0, 6, 12, 18].map(|first| {
            let page = list(&mut server, now, 1, all, first);
            assert_eq!((page.total, page.first), (14, first));
            page.rooms.len()
        });
        assert_eq!(sizes, [6, 6, 2, 0]);
        let policy = Filter {
            policy: Some(3),
            ..all
        };
        assert_eq!(list(&mut server, now, 1, policy, 0).total, 2);
        let unrestricted = Filter {
            is_unrestricted: Some(true),
            ..policy
        };
        assert_eq!(list(&mut server, now, 1, unrestricted, 0).total, 1);
        // Another version sees none, but learns why.
        let page = list(&mut server, now, 2, all, 0);
        assert!(page.rooms.is_empty() && page.only_other_builds);
    }
}
