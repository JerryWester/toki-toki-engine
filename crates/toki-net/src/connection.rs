//! The connection to the opponent of a quick match, or to a player whose address
//! is known. It begins before the first match and lasts until one of the two has had enough.
//!
//! Besides the packets of the matches, both send their [`State`] over and over.
//! So nothing has to be confirmed, and a lost packet does no harm.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use toki_matchmaker::{MAX_PACKET, socket};

use crate::search::random;
use crate::transport::{Transport, socket_to};

/// First byte of every packet between two players.
pub(crate) mod tag {
    /// Of the way to a connection ([`crate::search`]).
    pub const PUNCH: u8 = 0x10;
    /// The sender's build number, then a [`super::State`].
    pub const STATE: u8 = 0x11;
    /// The round, then a packet of its match.
    pub const MATCH: u8 = 0x12;
    /// The other player leaves.
    pub const BYE: u8 = 0x13;
}

const STATE_INTERVAL: Duration = Duration::from_millis(100);
/// Silence after which the other player counts as gone. Entering a battle can
/// hold a slow computer up for half a minute. Within a match, the session
/// notices sooner.
const GONE_AFTER: Duration = Duration::from_secs(60);
/// Packets that a match has not asked for yet, while it is still loading.
const MOST_PACKETS: usize = 128;
/// No code of a character or a stage is longer.
const LONGEST_CODE: usize = 16;
/// Nor is a created character, by far.
const LONGEST_CREATED: usize = 600;

/// What a player chose for one match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    /// The character's code and costume, and the set of skills that it was
    /// chosen with.
    pub character: String,
    pub costume: u32,
    pub preset: u32,
    /// The ids of the skills in all slots and the number of the Super Soul,
    /// which count and not what the set says. A created character has its own.
    pub skills: Option<[i16; crate::SKILL_SLOTS]>,
    pub super_soul: Option<u16>,
    /// All about a created character. This crate only passes it on.
    pub created: Option<Vec<u8>>,
    pub stage: String,
    /// Any random number.
    pub seed_share: u32,
}

impl Chosen {
    fn is_sound(&self) -> bool {
        let created = self.created.as_ref();
        created.is_none_or(|c| c.len() <= LONGEST_CREATED)
            && [&self.character, &self.stage].iter().all(|code| {
                (1..=LONGEST_CODE).contains(&code.len())
                    && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
    }
}

/// What both players chose, in the order of the players, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreed {
    pub chosen: [Chosen; crate::PLAYERS],
    pub seed: u32,
    /// Whose stage it is.
    pub stage_of: usize,
}

impl Agreed {
    pub fn stage(&self) -> &str {
        &self.chosen[self.stage_of].stage
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    /// A random number of this [`Connection`]. Somebody who comes back with
    /// another one knows nothing of the matches so far.
    id: u64,
    player: u8,
    /// Counts the matches of this connection.
    round: u8,
    chosen: Option<Chosen>,
    /// The player wants to go on to the next match: a rematch, or the first one
    /// out of a room.
    wants_rematch: bool,
    /// The player's name, if it has been set.
    name: Option<String>,
}

impl State {
    fn is_sound(&self) -> bool {
        self.chosen.as_ref().is_none_or(Chosen::is_sound)
            && self.name.as_deref().is_none_or(toki_matchmaker::is_name)
    }
}

/// Why two players who know each other's address can't play together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    /// The other one has another version of the engine or of the game's files.
    OtherBuild,
    /// Both are player 1, or both are player 2.
    SamePlayer,
}

struct Shared {
    socket: UdpSocket,
    peer: SocketAddr,
    ours: State,
    theirs: State,
    /// Packets for the match of this round.
    packets: VecDeque<Vec<u8>>,
    /// Only the same can play together.
    build: u64,
    /// `None` as long as nothing came from somebody who may come at any time.
    last_heard: Option<Instant>,
    last_sent: Option<Instant>,
    mismatch: Option<Mismatch>,
    /// The two have agreed on a match, so both have to stay the same.
    has_agreed: bool,
    /// The other player left, or lost the connection.
    is_gone: bool,
}

impl Shared {
    fn send(&self, parts: &[&[u8]]) {
        if let Err(e) = self.socket.send_to(&parts.concat(), self.peer) {
            // Same as a lost packet.
            log::debug!("UDP send to {}: {e}", self.peer);
        }
    }

    fn send_state(&mut self) {
        let state = bincode::serialize(&self.ours).expect("a state always serializes");
        self.send(&[&[tag::STATE], &self.build.to_le_bytes(), &state]);
        self.last_sent = Some(Instant::now());
    }

    fn receive(&mut self) {
        let mut buffer = [0; MAX_PACKET];
        let mut packets = Vec::new();
        while let Some((from, packet)) = socket::receive(&self.socket, &mut buffer) {
            if from == self.peer {
                packets.push(packet.to_vec());
            }
        }
        for packet in packets {
            self.take(&packet);
        }
    }

    fn take(&mut self, packet: &[u8]) {
        let Some((&tag, body)) = packet.split_first() else {
            return;
        };
        match tag {
            tag::STATE => {
                let Some((build, body)) = body.split_first_chunk() else {
                    return;
                };
                self.mismatch = None;
                if u64::from_le_bytes(*build) != self.build {
                    // The rest can look different there.
                    self.mismatch = Some(Mismatch::OtherBuild);
                } else if let Ok(state) = bincode::deserialize::<State>(body) {
                    self.note_state(state);
                } else {
                    return;
                }
            }
            tag::MATCH => {
                if let Some((&round, body)) = body.split_first()
                    && round == self.ours.round
                {
                    if self.packets.len() == MOST_PACKETS {
                        self.packets.pop_front();
                    }
                    self.packets.push_back(body.to_vec());
                }
            }
            tag::BYE => self.is_gone = true,
            _ => return,
        }
        self.last_heard = Some(Instant::now());
    }

    fn note_state(&mut self, state: State) {
        if state.player == self.ours.player {
            self.mismatch = Some(Mismatch::SamePlayer);
            return;
        }
        if self.theirs.id != state.id {
            if self.has_agreed {
                self.is_gone = true;
                return;
            }
            // Nothing is lost by starting over with them. What came before was
            // for the last connection, if there was one.
            self.packets.clear();
            self.theirs = State::default();
        }
        // Packets can overtake each other, and rounds only go up.
        let ahead = state.round.wrapping_sub(self.theirs.round);
        if ahead < 128 && state.is_sound() {
            self.theirs = state;
        }
    }
}

/// Says goodbye when it is dropped.
pub struct Connection {
    shared: Rc<RefCell<Shared>>,
    player: usize,
    /// The seed of the first match, if it is from the server.
    seed: Option<u32>,
}

impl Connection {
    /// One to an opponent that the server found.
    pub(crate) fn found(
        socket: UdpSocket,
        peer: SocketAddr,
        player: usize,
        seed: u32,
        build: u64,
    ) -> Self {
        let connection = Self::new(socket, peer, player, Some(seed), build);
        // They were there just now.
        connection.shared.borrow_mut().last_heard = Some(Instant::now());
        connection
    }

    /// One to a player at a known address, who may come at any time. This player
    /// listens on `port`. `build` stands for everything that has to be the same
    /// for the two ([`crate::build_number`]).
    pub fn direct(port: u16, peer: SocketAddr, player: usize, build: u64) -> std::io::Result<Self> {
        Ok(Self::new(socket_to(port, peer)?, peer, player, None, build))
    }

    fn new(
        socket: UdpSocket,
        peer: SocketAddr,
        player: usize,
        seed: Option<u32>,
        build: u64,
    ) -> Self {
        let mut shared = Shared {
            socket,
            peer,
            ours: State {
                // 0 is that of nobody.
                id: random() as u64 | 1,
                player: player as u8,
                ..State::default()
            },
            theirs: State::default(),
            packets: VecDeque::new(),
            build,
            last_heard: None,
            last_sent: None,
            mismatch: None,
            has_agreed: false,
            is_gone: false,
        };
        // The other player may be waiting to hear this.
        shared.send_state();
        Self {
            shared: Rc::new(RefCell::new(shared)),
            player,
            seed,
        }
    }

    /// 0 or 1: the fighter this player drives in every match.
    pub fn player(&self) -> usize {
        self.player
    }

    pub fn peer(&self) -> SocketAddr {
        self.shared.borrow().peer
    }

    /// Call every frame, also during a match. Says whether the other player is
    /// still there.
    pub fn update(&mut self) -> bool {
        let shared = &mut *self.shared.borrow_mut();
        shared.receive();
        if shared
            .last_sent
            .is_none_or(|t| t.elapsed() >= STATE_INTERVAL)
        {
            shared.send_state();
        }
        let is_silent = |t: Instant| t.elapsed() >= GONE_AFTER;
        shared.is_gone |= shared.last_heard.is_some_and(is_silent);
        !shared.is_gone
    }

    /// Whether anything has come from the other player yet.
    pub fn is_met(&self) -> bool {
        self.shared.borrow().last_heard.is_some()
    }

    /// Why the two can't play, as long as neither changes something.
    pub fn mismatch(&self) -> Option<Mismatch> {
        self.shared.borrow().mismatch
    }

    /// Settles what this player wants in the next match.
    pub fn choose(&mut self, chosen: Chosen) {
        let shared = &mut *self.shared.borrow_mut();
        shared.ours.chosen = Some(chosen);
        shared.send_state();
    }

    /// The next match, once both players have chosen.
    pub fn agreed(&self) -> Option<Agreed> {
        let shared = &mut *self.shared.borrow_mut();
        let (ours, theirs) = (&shared.ours, &shared.theirs);
        if ours.round != theirs.round || shared.mismatch.is_some() {
            return None;
        }
        let mut chosen = [ours.chosen.clone()?, theirs.chosen.clone()?];
        if self.player == 1 {
            chosen.swap(0, 1);
        }
        shared.has_agreed = true;
        let from_server = self.seed.filter(|_| ours.round == 0);
        let seed = from_server
            .unwrap_or_else(|| crate::setup::agreed_seed(chosen.each_ref().map(|c| c.seed_share)));
        Some(Agreed {
            stage_of: (seed & 1) as usize,
            chosen,
            seed,
        })
    }

    /// The way for the packets of the match that both agreed on.
    pub fn transport(&self) -> ConnectionTransport {
        ConnectionTransport {
            round: self.shared.borrow().ours.round,
            shared: self.shared.clone(),
        }
    }

    /// Tells the other player that this one wants another match.
    pub fn ask_for_rematch(&mut self) {
        let shared = &mut *self.shared.borrow_mut();
        shared.ours.wants_rematch = true;
        shared.send_state();
    }

    /// Tells the other player who this is. Something that is no name is left
    /// out.
    pub fn set_name(&mut self, name: &str) {
        let shared = &mut *self.shared.borrow_mut();
        shared.ours.name = toki_matchmaker::is_name(name).then(|| name.to_owned());
        shared.send_state();
    }

    pub fn their_name(&self) -> Option<String> {
        self.shared.borrow().theirs.name.clone()
    }

    /// Whether this player and the other one want to go on to the next match.
    pub fn are_ready(&self) -> [bool; 2] {
        let shared = self.shared.borrow();
        let (ours, theirs) = (&shared.ours, &shared.theirs);
        let is_ahead = theirs.round == ours.round.wrapping_add(1);
        let is_ready = theirs.round == ours.round && theirs.wants_rematch;
        [ours.wants_rematch, is_ready || is_ahead]
    }

    /// Like [`Self::ask_for_rematch`], but it can be taken back. That is too
    /// late if the other player has gone on already.
    pub fn set_ready(&mut self, is_ready: bool) {
        let shared = &mut *self.shared.borrow_mut();
        shared.ours.wants_rematch = is_ready;
        shared.send_state();
    }

    /// Goes on to the next round if both want it. Says whether it did.
    pub fn begin_rematch(&mut self) -> bool {
        let shared = &mut *self.shared.borrow_mut();
        let (ours, theirs) = (&shared.ours, &shared.theirs);
        let next = ours.round.wrapping_add(1);
        // Whoever learns of it first goes ahead.
        let do_both = theirs.round == ours.round && theirs.wants_rematch && ours.wants_rematch;
        if theirs.round != next && !do_both {
            return false;
        }
        shared.ours = State {
            id: ours.id,
            player: ours.player,
            round: next,
            name: ours.name.clone(),
            ..State::default()
        };
        shared.packets.clear();
        shared.send_state();
        true
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let shared = &mut *self.shared.borrow_mut();
        // Whoever left may have come back already, and would leave again.
        if shared.is_gone {
            return;
        }
        for _ in 0..3 {
            // The choice can be why this one leaves, and new to the other.
            shared.send_state();
            shared.send(&[&[tag::BYE]]);
        }
    }
}

/// The packets of one match over a [`Connection`].
pub struct ConnectionTransport {
    shared: Rc<RefCell<Shared>>,
    round: u8,
}

impl Transport for ConnectionTransport {
    fn send(&mut self, packet: &[u8]) {
        let shared = self.shared.borrow();
        shared.send(&[&[tag::MATCH, self.round], packet]);
    }

    fn receive(&mut self) -> Vec<Vec<u8>> {
        let shared = &mut *self.shared.borrow_mut();
        if shared.ours.round != self.round {
            return Vec::new();
        }
        shared.receive();
        shared.packets.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTS: [u16; 2] = [7971, 7972];

    fn connect(player: usize) -> Connection {
        let peer = SocketAddr::from(([127, 0, 0, 1], PORTS[1 - player]));
        let mut connection = Connection::direct(PORTS[player], peer, player, 5).unwrap();
        connection.choose(Chosen {
            character: "GOK".to_owned(),
            costume: 0,
            preset: 0,
            skills: None,
            super_soul: None,
            created: None,
            stage: "BFten".to_owned(),
            seed_share: player as u32,
        });
        connection
    }

    /// Ends one without a goodbye, as a crash does.
    fn crash(connection: Connection) {
        connection.shared.borrow_mut().is_gone = true;
    }

    fn until_agreed(players: &mut [Connection; 2]) {
        let start = Instant::now();
        while !players.iter().all(|p| p.agreed().is_some()) {
            for player in &mut *players {
                assert!(player.update());
            }
            assert!(start.elapsed() < Duration::from_secs(5), "they never agree");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn after_a_crash_two_players_find_each_other_again() {
        let mut players = [connect(0), connect(1)];
        until_agreed(&mut players);
        let [mut stays, crashes] = players;
        crash(crashes);
        // The new one hears of the last match first.
        let mut back = connect(1);
        stays.shared.borrow_mut().send_state();
        std::thread::sleep(Duration::from_millis(20));
        assert!(back.update());
        // Their match is over.
        assert!(!stays.update());
        drop(stays);
        until_agreed(&mut [connect(0), back]);
    }
}
