//! The connection to the opponent of a quick match. It begins before the
//! first match and lasts until one of the two has had enough.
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

use crate::transport::Transport;

/// First byte of every packet between two players.
pub(crate) mod tag {
    /// Of the way to a connection ([`crate::search`]).
    pub const PUNCH: u8 = 0x10;
    /// A [`super::State`].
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

/// What a player chose for one match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    /// The character's code, costume and set of skills.
    pub character: String,
    pub costume: u32,
    pub preset: u32,
    pub stage: String,
    /// Any random number.
    pub seed_share: u32,
}

impl Chosen {
    fn is_sound(&self) -> bool {
        [&self.character, &self.stage].iter().all(|code| {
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
    /// Counts the matches of this connection.
    round: u8,
    chosen: Option<Chosen>,
    /// The match is over and the player wants another one.
    wants_rematch: bool,
}

struct Shared {
    socket: UdpSocket,
    peer: SocketAddr,
    ours: State,
    theirs: State,
    /// Packets for the match of this round.
    packets: VecDeque<Vec<u8>>,
    last_heard: Instant,
    last_sent: Option<Instant>,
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
        self.send(&[&[tag::STATE], &state]);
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
                let Ok(state) = bincode::deserialize::<State>(body) else {
                    return;
                };
                // Packets can overtake each other, and rounds only go up.
                let ahead = state.round.wrapping_sub(self.theirs.round);
                if ahead < 128 && state.chosen.as_ref().is_none_or(Chosen::is_sound) {
                    self.theirs = state;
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
        self.last_heard = Instant::now();
    }
}

/// Says goodbye when it is dropped.
pub struct Connection {
    shared: Rc<RefCell<Shared>>,
    player: usize,
    /// The seed of the first match, from the server.
    seed: u32,
}

impl Connection {
    pub(crate) fn new(socket: UdpSocket, peer: SocketAddr, player: usize, seed: u32) -> Self {
        let mut shared = Shared {
            socket,
            peer,
            ours: State::default(),
            theirs: State::default(),
            packets: VecDeque::new(),
            last_heard: Instant::now(),
            last_sent: None,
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
        shared.is_gone |= shared.last_heard.elapsed() >= GONE_AFTER;
        !shared.is_gone
    }

    /// Settles what this player wants in the next match.
    pub fn choose(&mut self, chosen: Chosen) {
        let shared = &mut *self.shared.borrow_mut();
        shared.ours.chosen = Some(chosen);
        shared.send_state();
    }

    /// The next match, once both players have chosen.
    pub fn agreed(&self) -> Option<Agreed> {
        let shared = self.shared.borrow();
        let (ours, theirs) = (&shared.ours, &shared.theirs);
        if ours.round != theirs.round {
            return None;
        }
        let mut chosen = [ours.chosen.clone()?, theirs.chosen.clone()?];
        if self.player == 1 {
            chosen.swap(0, 1);
        }
        let seed = match ours.round {
            0 => self.seed,
            _ => crate::setup::agreed_seed(chosen.each_ref().map(|c| c.seed_share)),
        };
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

    /// Goes on to the next round if both want it. Says whether it did.
    pub fn begin_rematch(&mut self) -> bool {
        let shared = &mut *self.shared.borrow_mut();
        let (ours, theirs) = (&shared.ours, &shared.theirs);
        let next = ours.round.wrapping_add(1);
        // Whoever learns of it first goes ahead.
        let is_wanted = theirs.round == next || theirs.round == ours.round && theirs.wants_rematch;
        if !ours.wants_rematch || !is_wanted {
            return false;
        }
        shared.ours = State {
            round: next,
            ..State::default()
        };
        shared.packets.clear();
        shared.send_state();
        true
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let shared = self.shared.borrow();
        for _ in 0..3 {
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
