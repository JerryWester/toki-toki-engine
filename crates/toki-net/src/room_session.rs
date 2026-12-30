//! A match between the players of a room: the handshake before it, and the
//! rollback session.
//!
//! GGRS, which runs the matches of two, connects every player with every other
//! one. When somebody drops out there, the others may have got a different
//! number of their last inputs, and GGRS stops with a panic if that is further
//! back than it can roll. In a room, everything goes to the host instead, who
//! passes it on. Only the host says up to which tick a player was there, and
//! passes on exactly the inputs up to it, so all others see the same.
//!
//! Guests who can reach each other also send their inputs directly, which is
//! faster. Whatever arrives first counts. But no guest takes a tick for settled
//! before the host has its inputs too: if somebody leaves whose last inputs never
//! reached the host, those who have them take them back.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use toki_sim::{BattleWorld, Departure, Ending, PlayerInput, Simulation, TICK_RATE_HZ};

use crate::replay::{ReplaySetup, team_sizes};
use crate::session::{Event, FinalTick, Progress, SessionConfig, Stats, settled};
use crate::setup::{Controls, MatchSetup, SetupError, agreed_seed};

/// An unreliable way for packets between the players of a room, who are numbered
/// by their fighters. Like [`crate::Transport`] otherwise.
pub trait RoomTransport {
    /// From the host to anybody, or from a guest to the host or to whom it
    /// [`Self::reaches`].
    fn send(&mut self, to: usize, packet: &[u8]);

    /// Whether this guest has a direct way to another guest now. That can change
    /// at any time.
    fn reaches(&self, _to: usize) -> bool {
        false
    }

    /// Every packet that arrived since the last call, and who sent it.
    fn receive(&mut self) -> Vec<(usize, Vec<u8>)>;
}

/// How the match is set up, the same on all machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomMatch {
    pub players: usize,
    /// The one who is connected with everybody.
    pub host: usize,
    pub departure: Departure,
}

const SETUP_INTERVAL: Duration = Duration::from_millis(100);
/// Inputs for one packet, in all. More are sent the next time.
const MOST_INPUTS: usize = 100;
/// Nobody can be this many ticks ahead of the others.
const FAR_AHEAD: usize = 256;
/// How many of the last checksums are kept to be compared.
const CHECKSUMS: usize = 32;

#[derive(Serialize, Deserialize)]
enum Packet {
    /// The setup of this player. The host passes it on to the others. An empty
    /// one is of somebody who left before the match.
    Setup(u8, Vec<u8>),
    Play(Play),
    /// The sender leaves the match, or tells the receiver that the match goes
    /// on without them.
    Leave,
    Direct(Direct),
}

#[derive(Default, Serialize, Deserialize)]
struct Play {
    /// The next tick of the sender.
    tick: u32,
    /// By how many ticks the sender believes to be ahead.
    ahead: f32,
    /// The sender's clock in milliseconds, and the last one that came from the
    /// receiver, with the time since then.
    time: u32,
    echo: Option<(u32, u32)>,
    /// How many inputs of each player the sender has.
    have: Vec<u32>,
    inputs: Vec<Inputs>,
    /// From the host: from which tick on a player is gone.
    gone: Vec<Option<u32>>,
    /// Of the battle after so many ticks.
    checksum: Option<(u32, u64)>,
}

/// From one guest to another.
#[derive(Serialize, Deserialize)]
struct Direct {
    /// How many inputs of the receiver the sender has.
    have: u32,
    /// The sender's.
    inputs: Inputs,
}

/// Some inputs of one player in a row.
#[derive(Serialize, Deserialize)]
struct Inputs {
    player: u8,
    first: u32,
    inputs: Vec<[u8; PlayerInput::WIRE_SIZE]>,
}

fn encode(packet: &Packet) -> Vec<u8> {
    bincode::serialize(packet).expect("packets always serialize")
}

/// Waits until everybody has loaded the battle.
pub struct RoomLobby {
    transport: Box<dyn RoomTransport>,
    room: RoomMatch,
    ours: MatchSetup,
    /// Those of all players as they were sent, which are empty for somebody
    /// who left.
    setups: Vec<Option<(Vec<u8>, Option<MatchSetup>)>>,
    last_sent: Option<Instant>,
    is_lost: bool,
}

impl RoomLobby {
    pub fn new(
        transport: impl RoomTransport + 'static,
        setup: MatchSetup,
        room: RoomMatch,
    ) -> Self {
        assert!(setup.player < room.players && room.host < room.players);
        let mut setups = vec![None; room.players];
        setups[setup.player] = Some((setup.encode(), Some(setup.clone())));
        Self {
            transport: Box::new(transport),
            room,
            ours: setup,
            setups,
            last_sent: None,
            is_lost: false,
        }
    }

    fn is_host(&self) -> bool {
        self.ours.player == self.room.host
    }

    /// The host left, so there will be no match.
    pub fn is_lost(&self) -> bool {
        self.is_lost
    }

    /// On the host's machine: this player has left.
    pub fn drop_player(&mut self, player: usize) {
        if self.is_host() && player != self.ours.player {
            self.setups[player].get_or_insert_default();
        }
    }

    /// Like [`crate::Lobby::poll`].
    pub fn poll(&mut self) -> Result<bool, SetupError> {
        let mut result = Ok(());
        for (from, packet) in self.transport.receive() {
            let Ok(packet) = bincode::deserialize(&packet) else {
                continue;
            };
            if !self.is_host() && from != self.room.host {
                // Another guest who has begun already.
                continue;
            }
            match packet {
                Packet::Setup(player, bytes) => {
                    let player = usize::from(player);
                    let is_known = self.setups.get(player).is_none_or(Option::is_some);
                    if is_known || self.is_host() && from != player {
                        continue;
                    }
                    if bytes.is_empty() {
                        self.setups[player] = Some((bytes, None));
                        continue;
                    }
                    let Some(setup) = MatchSetup::decode(&bytes) else {
                        continue;
                    };
                    match setup.and_then(|s| self.ours.check(&s).map(|()| s)) {
                        Ok(setup) if setup.player == player => {
                            self.setups[player] = Some((bytes, Some(setup)));
                        }
                        Ok(_) => {}
                        Err(e) => result = Err(e),
                    }
                }
                Packet::Leave if self.is_host() => self.drop_player(from),
                Packet::Leave => self.is_lost = true,
                Packet::Play(_) | Packet::Direct(_) => {}
            }
        }
        if self.last_sent.is_none_or(|t| t.elapsed() >= SETUP_INTERVAL) {
            self.last_sent = Some(Instant::now());
            let own = self.ours.player;
            if !self.is_host() {
                send_setups(
                    &mut *self.transport,
                    &self.setups,
                    own..own + 1,
                    self.room.host,
                );
            }
        }
        result.map(|()| self.setups.iter().all(Option::is_some))
    }

    /// Applies all setups to `world`, a battle freshly loaded on the agreed
    /// stage, and starts the session. [`Self::poll`] has to have returned
    /// `Ok(true)`.
    pub fn start(self, world: &mut BattleWorld, config: SessionConfig) -> RoomSession {
        let mut shares = Vec::new();
        let mut controls = Vec::new();
        let mut gone = Vec::new();
        let mut setups = Vec::new();
        for setup in self.setups {
            let (bytes, setup) = setup.expect("everybody is ready");
            gone.push(setup.is_none().then_some(0));
            shares.push(setup.as_ref().map_or(0, |s| s.seed_share));
            controls.push(setup.map_or_else(Controls::default, |s| s.controls));
            setups.push(Some((bytes, None)));
        }
        let setup = ReplaySetup {
            stage: self.ours.stage,
            seed: agreed_seed(&shares),
            player: self.ours.player,
            controls,
            // A quest has its own beginning and end.
            ending: world.quest.is_none().then_some(Ending::Online),
            ai: vec![None; self.room.players],
            fighters: None,
            teams: team_sizes(world),
        };
        setup.apply(world);
        let own = setup.player;
        let is_host = own == self.room.host;
        let peers = (0..self.room.players)
            .filter(|&p| p != own && (is_host || p == self.room.host) && gone[p].is_none())
            .map(|player| Peer {
                // The host has begun already.
                last_heard: (!is_host).then(Instant::now),
                ..Peer::new(player, self.room.players)
            })
            .collect();
        let mut queues = vec![Queue::default(); self.room.players];
        // What comes before the first input that is delayed.
        queues[own].inputs = vec![PlayerInput::default(); config.input_delay].into();
        RoomSession {
            transport: self.transport,
            room: self.room,
            setup,
            config,
            setups,
            queues,
            gone,
            peers,
            direct: vec![0; self.room.players],
            tick: 0,
            recent: VecDeque::new(),
            finals: Vec::new(),
            checksums: VecDeque::new(),
            started: Instant::now(),
            last_setups: None,
            events: Vec::new(),
            stats: Stats::default(),
            is_desynced: false,
        }
    }
}

type Setups = [Option<(Vec<u8>, Option<MatchSetup>)>];

fn send_setups(
    transport: &mut dyn RoomTransport,
    setups: &Setups,
    of: std::ops::Range<usize>,
    to: usize,
) {
    for player in of.filter(|&player| player != to) {
        if let Some((bytes, _)) = &setups[player] {
            transport.send(to, &encode(&Packet::Setup(player as u8, bytes.clone())));
        }
    }
}

/// The inputs of one player that somebody may still need.
#[derive(Clone, Default)]
struct Queue {
    /// How many came before these.
    first: usize,
    inputs: VecDeque<PlayerInput>,
    last: PlayerInput,
}

impl Queue {
    fn count(&self) -> usize {
        self.first + self.inputs.len()
    }

    fn push(&mut self, input: PlayerInput) {
        self.inputs.push_back(input);
        self.last = input;
    }

    /// What is known or guessed: most often, nothing changes.
    fn at(&self, tick: usize) -> PlayerInput {
        let known = tick.checked_sub(self.first);
        *known.and_then(|i| self.inputs.get(i)).unwrap_or(&self.last)
    }

    fn forget_before(&mut self, tick: usize) {
        let old = tick.saturating_sub(self.first).min(self.inputs.len());
        self.inputs.drain(..old);
        self.first += old;
    }
}

/// Somebody at the other end of a line.
struct Peer {
    player: usize,
    /// How many inputs of each player they have.
    have: Vec<usize>,
    tick: usize,
    ahead: f32,
    /// By how much this side is ahead of them, smoothed.
    our_lead: f32,
    /// Their clock, for the echo.
    time: Option<u32>,
    /// `None` until they have begun.
    last_heard: Option<Instant>,
    is_interrupted: bool,
    /// In seconds, smoothed.
    ping: Option<f32>,
    /// What they said, as long as this side is not there yet.
    checksum: Option<(usize, u64)>,
}

impl Peer {
    fn new(player: usize, players: usize) -> Self {
        Self {
            player,
            have: vec![0; players],
            tick: 0,
            ahead: 0.0,
            our_lead: 0.0,
            time: None,
            last_heard: None,
            is_interrupted: false,
            ping: None,
            checksum: None,
        }
    }

    /// How far each side is ahead of the other, as both see it.
    fn lead(&self) -> f32 {
        (self.our_lead - self.ahead) * 0.5
    }
}

/// A tick that a late input may still change.
struct Past {
    before: BattleWorld,
    inputs: Vec<PlayerInput>,
}

pub struct RoomSession {
    transport: Box<dyn RoomTransport>,
    room: RoomMatch,
    setup: ReplaySetup,
    config: SessionConfig,
    /// For guests who do not have them all yet.
    setups: Vec<Option<(Vec<u8>, Option<MatchSetup>)>>,
    last_setups: Option<Instant>,
    queues: Vec<Queue>,
    /// From which tick on each player is gone.
    gone: Vec<Option<usize>>,
    /// All guests who are still there, or only the host.
    peers: Vec<Peer>,
    /// How many of this guest's inputs each of the others has, as they said
    /// themselves.
    direct: Vec<usize>,
    /// The next one.
    tick: usize,
    /// The ticks right before it.
    recent: VecDeque<Past>,
    finals: Vec<FinalTick>,
    checksums: VecDeque<(usize, u64)>,
    started: Instant,
    events: Vec<Event>,
    stats: Stats,
    is_desynced: bool,
}

impl RoomSession {
    fn own(&self) -> usize {
        self.setup.player
    }

    fn is_host(&self) -> bool {
        self.own() == self.room.host
    }

    pub fn setup(&self) -> &ReplaySetup {
        &self.setup
    }

    pub fn take_final_ticks(&mut self) -> Vec<FinalTick> {
        std::mem::take(&mut self.finals)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Round trip to the host, or to the slowest guest.
    pub fn ping(&self) -> Option<Duration> {
        let pings = self.peers.iter().filter_map(|p| p.ping);
        pings.reduce(f32::max).map(Duration::from_secs_f32)
    }

    pub fn tick_scale(&self) -> f32 {
        let lead = self.peers.iter().map(Peer::lead).fold(0.0, f32::max);
        if lead >= 1.0 { 1.1 } else { 1.0 }
    }

    /// On the host's machine: the match goes on without this player. On that of
    /// a guest: without the host.
    pub fn drop_player(&mut self, player: usize) {
        let Some(at) = self.peers.iter().position(|p| p.player == player) else {
            return;
        };
        self.peers.remove(at);
        if self.is_host() {
            self.note_gone(player, self.queues[player].count());
            return;
        }
        // Only the host could say who is still there.
        let mut others = Vec::new();
        let own = self.own();
        for other in (0..self.room.players).filter(|&p| p != own) {
            if self.gone[other].is_none() {
                others.push(other);
            }
            // Nothing more comes of those either who had left before.
            let count = self.queues[other].count();
            self.gone[other] = Some(self.gone[other].map_or(count, |gone| gone.min(count)));
        }
        self.events.push(match others[..] {
            [only] => Event::PlayerLeft(only),
            _ => Event::Disconnected,
        });
    }

    fn note_gone(&mut self, player: usize, tick: usize) {
        if self.gone[player].is_none() {
            self.gone[player] = Some(tick);
            self.events.push(Event::PlayerLeft(player));
        }
    }

    fn input_at(&self, player: usize, tick: usize) -> PlayerInput {
        match self.gone[player] {
            Some(gone) if tick >= gone => PlayerInput::departed(self.room.departure),
            _ => self.queues[player].at(tick),
        }
    }

    /// How many ticks have all their inputs.
    fn known(&self) -> usize {
        let known = |player: usize| {
            let count = self.queues[player].count();
            match self.gone[player] {
                // On the way from the host are the last inputs of those who are gone.
                Some(gone) if count >= gone => usize::MAX,
                _ => count,
            }
        };
        (0..self.room.players).map(known).min().unwrap_or(0)
    }

    /// How many ticks nothing can change any more. A guest can have inputs from
    /// another one that the host has not. If that one leaves now, they do not
    /// count.
    fn settled(&self) -> usize {
        let settled = |(player, queue): (usize, &Queue)| {
            let count = queue.count();
            match (self.gone[player], self.peers.first()) {
                (Some(gone), _) if count >= gone => usize::MAX,
                (None, Some(host)) if !self.is_host() && player != self.own() => {
                    count.min(host.have[player])
                }
                _ => count,
            }
        };
        let queues = self.queues.iter().enumerate();
        queues.map(settled).min().unwrap_or(0)
    }

    /// Like [`crate::Session::advance`].
    pub fn advance(&mut self, world: &mut BattleWorld, input: PlayerInput) -> Progress {
        self.finals.clear();
        self.receive();
        self.watch_for_silence();
        self.correct(world);
        self.settle(world);
        let is_free = self.tick < self.known().saturating_add(self.config.max_rollback);
        if is_free {
            let own = self.own();
            self.queues[own].push(settled(input));
            self.step(world);
        }
        self.send();
        if is_free {
            Progress::Stepped
        } else {
            Progress::Waiting
        }
    }

    fn step(&mut self, world: &mut BattleWorld) {
        let players = 0..self.room.players;
        let inputs: Vec<_> = players.map(|p| self.input_at(p, self.tick)).collect();
        self.recent.push_back(Past {
            before: world.clone(),
            inputs: inputs.clone(),
        });
        world.advance(&inputs);
        self.tick += 1;
    }

    /// Goes back to the first tick with a wrong guess, and on from there.
    fn correct(&mut self, world: &mut BattleWorld) {
        let first = self.tick - self.recent.len();
        let is_wrong = |(i, past): (usize, &Past)| {
            let mut inputs = past.inputs.iter().enumerate();
            inputs.any(|(p, used)| self.input_at(p, first + i) != *used)
        };
        let Some(at) = self.recent.iter().enumerate().position(is_wrong) else {
            return;
        };
        let depth = self.recent.len() - at;
        *world = self.recent[at].before.clone();
        self.recent.truncate(at);
        self.tick -= depth;
        for _ in 0..depth {
            self.step(world);
        }
        self.stats.rollbacks += 1;
        self.stats.resimulated += depth as u64;
        self.stats.deepest = self.stats.deepest.max(depth as u64);
    }

    /// Hands out the ticks that nothing can change any more.
    fn settle(&mut self, world: &BattleWorld) {
        let settled = self.settled();
        while self.tick - self.recent.len() < settled
            && let Some(past) = self.recent.pop_front()
        {
            let checksum = self.recent.front().map_or(world, |p| &p.before).checksum();
            self.finals.push(FinalTick {
                inputs: past.inputs,
                checksum,
            });
            let count = self.tick - self.recent.len();
            if count.is_multiple_of(self.config.desync_check_interval as usize) {
                self.checksums.push_back((count, checksum));
                if self.checksums.len() > CHECKSUMS {
                    self.checksums.pop_front();
                }
            }
        }
        for peer in &mut self.peers {
            let Some((count, theirs)) = peer.checksum else {
                continue;
            };
            let ours = self.checksums.iter().find(|(c, _)| *c == count);
            if self.checksums.back().is_some_and(|(c, _)| *c >= count) {
                peer.checksum = None;
            }
            if let Some(&(_, ours)) = ours
                && ours != theirs
                && !self.is_desynced
            {
                self.is_desynced = true;
                self.events.push(Event::Desync {
                    tick: count as u64,
                    ours,
                    theirs,
                });
            }
        }
        // Whoever still waits for an input has to get it from here.
        let first = self.tick - self.recent.len();
        for (player, queue) in self.queues.iter_mut().enumerate() {
            let is_sent = |peer: &&Peer| {
                let is_theirs = peer.player == player;
                !is_theirs && (self.setup.player == self.room.host || player == self.setup.player)
            };
            let had = self.peers.iter().filter(is_sent).map(|p| p.have[player]);
            queue.forget_before(had.min().unwrap_or(first).min(first));
        }
    }

    fn clock(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    fn receive(&mut self) {
        for (from, packet) in self.transport.receive() {
            let is_there = self.peers.iter().any(|p| p.player == from);
            match bincode::deserialize(&packet) {
                Ok(Packet::Leave) => self.drop_player(from),
                Ok(Packet::Direct(direct)) => self.note_direct(from, direct),
                Ok(Packet::Play(play)) if is_there => self.note(from, play),
                // They have been silent for too long, and do not know.
                Ok(Packet::Play(_)) if self.is_host() && from != self.own() => {
                    self.transport.send(from, &encode(&Packet::Leave));
                }
                _ => {}
            }
        }
    }

    fn note(&mut self, from: usize, play: Play) {
        let clock = self.clock();
        let (own, is_host, players) = (self.own(), self.is_host(), self.room.players);
        let is_sound = play.have.len() == players
            && play.ahead.is_finite()
            && (is_host || play.gone.len() == players);
        let Some(peer) = self.peers.iter_mut().find(|p| p.player == from) else {
            return;
        };
        if !is_sound {
            return;
        }
        peer.last_heard = Some(Instant::now());
        if std::mem::take(&mut peer.is_interrupted) {
            self.events.push(Event::Resumed);
        }
        // Packets can overtake each other. What one side has only grows.
        for (have, now) in peer.have.iter_mut().zip(&play.have) {
            *have = (*have).max(*now as usize);
        }
        if play.tick as usize >= peer.tick {
            peer.tick = play.tick as usize;
            peer.ahead = play.ahead;
            peer.time = Some(play.time);
            if let Some((sent, held)) = play.echo {
                let ping = clock.saturating_sub(sent).saturating_sub(held) as f32 / 1000.0;
                let ping = peer.ping.map_or(ping, |old| old + (ping - old) * 0.1);
                peer.ping = Some(ping);
                let now = peer.tick as f32 + ping * 0.5 * TICK_RATE_HZ;
                let lead = self.tick as f32 - now;
                peer.our_lead += (lead - peer.our_lead) * 0.1;
            }
            // One after the other, or a machine that is behind would never
            // get to any.
            if let Some((count, checksum)) = play.checksum.filter(|_| peer.checksum.is_none()) {
                peer.checksum = Some((count as usize, checksum));
            }
        }
        for sent in play.inputs {
            let player = usize::from(sent.player);
            let may_tell = if is_host {
                player == from
            } else {
                player != own
            };
            if player >= players || !may_tell || self.gone[player].is_some() && is_host {
                continue;
            }
            self.take_inputs(player, sent);
        }
        if is_host {
            return;
        }
        for (player, gone) in play.gone.into_iter().enumerate() {
            if let Some(tick) = gone.filter(|_| player != own) {
                self.note_gone(player, tick as usize);
            }
        }
    }

    fn take_inputs(&mut self, player: usize, sent: Inputs) {
        let queue = &mut self.queues[player];
        let Some(known) = queue.count().checked_sub(sent.first as usize) else {
            return;
        };
        for bytes in sent.inputs.into_iter().skip(known) {
            if queue.count() < self.tick + FAR_AHEAD {
                queue.push(PlayerInput::from_bytes(bytes));
            }
        }
    }

    /// From another guest, who only speaks for itself.
    fn note_direct(&mut self, from: usize, direct: Direct) {
        let is_guest = from < self.room.players && from != self.room.host && from != self.own();
        if self.is_host() || !is_guest || self.gone[from].is_some() {
            return;
        }
        self.direct[from] = self.direct[from].max(direct.have as usize);
        self.take_inputs(from, direct.inputs);
    }

    fn watch_for_silence(&mut self) {
        let limit = self.config.disconnect_after;
        let mut lost = Vec::new();
        for peer in &mut self.peers {
            let Some(silence) = peer.last_heard.map(|t| t.elapsed()) else {
                continue;
            };
            if silence >= limit {
                lost.push(peer.player);
            } else if silence >= limit / 5 && !peer.is_interrupted {
                peer.is_interrupted = true;
                self.events.push(Event::Interrupted {
                    disconnect_in: limit - silence,
                });
            }
        }
        for player in lost {
            self.drop_player(player);
        }
    }

    fn send(&mut self) {
        let clock = self.clock();
        let (own, is_host) = (self.own(), self.is_host());
        let repeats_setups = self
            .last_setups
            .is_none_or(|t| t.elapsed() >= SETUP_INTERVAL);
        if repeats_setups {
            self.last_setups = Some(Instant::now());
        }
        for peer in &self.peers {
            let Some(last_heard) = peer.last_heard else {
                // They have not begun yet, and maybe can't.
                if repeats_setups {
                    let everybody = 0..self.room.players;
                    send_setups(&mut *self.transport, &self.setups, everybody, peer.player);
                }
                continue;
            };
            let theirs = |player: usize| match is_host {
                true => player != peer.player,
                false => player == own,
            };
            let senders: Vec<_> = (0..self.room.players).filter(|&p| theirs(p)).collect();
            let most = MOST_INPUTS / senders.len();
            let inputs = senders.into_iter().filter_map(|player| {
                let inputs = self.inputs_from(player, peer.have[player], most);
                (!inputs.inputs.is_empty()).then_some(inputs)
            });
            let play = Play {
                tick: self.tick as u32,
                ahead: peer.our_lead,
                time: clock,
                echo: (peer.time).map(|time| (time, last_heard.elapsed().as_millis() as u32)),
                have: self.queues.iter().map(|q| q.count() as u32).collect(),
                inputs: inputs.collect(),
                gone: match is_host {
                    true => self.gone.iter().map(|g| g.map(|t| t as u32)).collect(),
                    false => Vec::new(),
                },
                checksum: (self.checksums.back()).map(|&(count, sum)| (count as u32, sum)),
            };
            (self.transport).send(peer.player, &encode(&Packet::Play(play)));
        }
        if is_host || self.peers.is_empty() {
            return;
        }
        // What the host has is not kept, and comes from there if it is missing.
        for other in (0..self.room.players).filter(|&p| p != own && p != self.room.host) {
            if self.gone[other].is_none() && self.transport.reaches(other) {
                let direct = Direct {
                    have: self.queues[other].count() as u32,
                    inputs: self.inputs_from(own, self.direct[other], MOST_INPUTS),
                };
                (self.transport).send(other, &encode(&Packet::Direct(direct)));
            }
        }
    }

    /// Those of a player for somebody who has this many already.
    fn inputs_from(&self, player: usize, have: usize, most: usize) -> Inputs {
        let queue = &self.queues[player];
        let first = have.max(queue.first);
        let left = queue.inputs.iter().skip(first - queue.first);
        Inputs {
            player: player as u8,
            first: first as u32,
            inputs: left.take(most).map(|i| i.to_bytes()).collect(),
        }
    }
}

impl Drop for RoomSession {
    fn drop(&mut self) {
        for peer in &self.peers {
            for _ in 0..3 {
                self.transport.send(peer.player, &encode(&Packet::Leave));
            }
        }
    }
}
