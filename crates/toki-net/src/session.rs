//! A running match.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use ggrs::{DesyncDetection, GgrsError, GgrsEvent, GgrsRequest, PlayerType, SessionBuilder};
use serde::{Deserialize, Serialize};
use toki_sim::{BattleWorld, PlayerInput, Simulation, TICK_RATE_HZ};

use crate::PLAYERS;
use crate::link::{Link, Peer};
use crate::replay::ReplaySetup;

/// [`PlayerInput`] in its wire format, which is what GGRS sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
struct WireInput([u8; PlayerInput::WIRE_SIZE]);

struct Config;

impl ggrs::Config for Config {
    type Input = WireInput;
    /// Buttons and stick are held state, so "still the same" is the best guess.
    type InputPredictor = ggrs::PredictRepeatLast;
    type State = BattleWorld;
    type Address = Peer;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// Ticks between a local press and its effect. Each tick hides a tick of
    /// latency that would otherwise show up as a rollback. Each player can
    /// pick their own.
    pub input_delay: usize,
    /// How many ticks the sim may run ahead of the other player's inputs, and
    /// so the deepest rollback. Past it, the match waits.
    pub max_rollback: usize,
    /// Ticks between checksum comparisons.
    pub desync_check_interval: u32,
    /// Silence before the other player counts as gone.
    pub disconnect_after: Duration,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            input_delay: 2,
            max_rollback: 8,
            desync_check_interval: 10,
            // Dragging a window on Windows can hold a game up for a while.
            disconnect_after: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// The lobby has not heard from the other player.
    NoPeer,
    /// GGRS refused the settings.
    Config(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPeer => write!(f, "no other player yet"),
            Self::Config(e) => write!(f, "bad session settings: {e}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<GgrsError> for SessionError {
    fn from(e: GgrsError) -> Self {
        Self::Config(e.to_string())
    }
}

/// What [`Session::advance`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// The world moved on by one tick. The input was used.
    Stepped,
    /// Still measuring the connection. The input was dropped.
    Connecting,
    /// The other player is too far behind to predict, so there is no new
    /// tick. The first input given while waiting is the one the next tick
    /// uses. `world` may still have been corrected.
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Connected,
    /// Nothing heard for a while; the player counts as gone after
    /// `disconnect_in` more.
    Interrupted {
        disconnect_in: Duration,
    },
    Resumed,
    /// The other player is gone. Their fighter stands still from here on. In
    /// a room: the host is gone, and with them the way to the others.
    Disconnected,
    /// In a room: this player is gone, and the match goes on.
    PlayerLeft(usize),
    /// The two machines simulate different fights. Reported once.
    Desync {
        tick: u64,
        ours: u64,
        theirs: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Times a prediction was wrong.
    pub rollbacks: u64,
    /// Ticks simulated again because of it.
    pub resimulated: u64,
    /// Longest rollback, in ticks.
    pub deepest: u64,
}

/// A tick that no late input can change any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalTick {
    /// What each fighter did, with the input delay counted in.
    pub inputs: Vec<PlayerInput>,
    /// The world's checksum after the tick.
    pub checksum: u64,
}

/// One player's end of an online match.
pub struct Session {
    ggrs: ggrs::P2PSession<Config>,
    setup: ReplaySetup,
    max_rollback: usize,
    /// The last ticks as simulated so far, oldest first. The checksum of the
    /// newest one comes with the next save.
    recent: VecDeque<FinalTick>,
    /// How many ticks of the match came before those. The clock of the battle
    /// can't say, because it stands still for a moment after a KO.
    taken: usize,
    events: Vec<Event>,
    desynced: bool,
    stats: Stats,
}

impl Session {
    pub(crate) fn new(
        link: Link,
        setup: ReplaySetup,
        config: SessionConfig,
    ) -> Result<Self, SessionError> {
        let local = setup.player;
        let ggrs = SessionBuilder::<Config>::new()
            .with_num_players(PLAYERS)?
            .with_fps(TICK_RATE_HZ as usize)?
            .with_input_delay(config.input_delay)
            .with_max_prediction_window(config.max_rollback)
            .with_desync_detection_mode(DesyncDetection::On {
                interval: config.desync_check_interval,
            })
            .with_disconnect_timeout(config.disconnect_after)
            .with_disconnect_notify_delay(config.disconnect_after / 5)
            .add_player(PlayerType::Local, local)?
            .add_player(PlayerType::Remote(Peer), PLAYERS - 1 - local)?
            .start_p2p_session(link)?;
        Ok(Self {
            ggrs,
            setup,
            max_rollback: config.max_rollback,
            recent: VecDeque::new(),
            taken: 0,
            events: Vec::new(),
            desynced: false,
            stats: Stats::default(),
        })
    }

    /// The fighter this player drives.
    pub fn local_player(&self) -> usize {
        self.setup.player
    }

    /// What the battle started from.
    pub fn setup(&self) -> &ReplaySetup {
        &self.setup
    }

    /// The ticks that became final since the last call, in order, starting
    /// with the first of the match. Call it after every [`Self::advance`]:
    /// the next one drops what was not taken.
    pub fn take_final_ticks(&mut self) -> Vec<FinalTick> {
        // The newest tick has no checksum yet, even without rollbacks.
        let open = self.max_rollback.max(1);
        let ready = self.recent.len().saturating_sub(open);
        self.taken += ready;
        self.recent.drain(..ready).collect()
    }

    /// Goes on without the other player, who said goodbye. Otherwise it would
    /// wait for them for a while.
    pub fn drop_peer(&mut self) {
        // It is an error if they are gone already.
        let _ = self.ggrs.disconnect_player(PLAYERS - 1 - self.setup.player);
    }

    /// Runs one 60 Hz tick with this player's input, first correcting `world`
    /// if inputs arrived that differ from what was predicted.
    ///
    /// Always pass the world the session was started with, and change it
    /// nowhere else.
    pub fn advance(&mut self, world: &mut BattleWorld, input: PlayerInput) -> Progress {
        self.take_final_ticks();
        self.ggrs
            .add_local_input(self.setup.player, WireInput(settled(input).to_bytes()))
            .expect("the local player is registered");
        let frame = self.ggrs.current_frame();
        let result = self.ggrs.advance_frame();
        self.collect_events();
        match result {
            Ok(requests) => {
                // At the prediction limit GGRS returns no error, only a list
                // without a new tick at its end.
                let stepped = self.ggrs.current_frame() > frame;
                self.fulfil(world, requests, stepped);
                if stepped {
                    Progress::Stepped
                } else {
                    Progress::Waiting
                }
            }
            Err(GgrsError::NotSynchronized) => Progress::Connecting,
            Err(e) => unreachable!("advance_frame with the local input set: {e}"),
        }
    }

    fn fulfil(
        &mut self,
        world: &mut BattleWorld,
        requests: Vec<GgrsRequest<Config>>,
        stepped: bool,
    ) {
        let mut rolled_back = false;
        let mut steps = 0u64;
        for request in requests {
            match request {
                GgrsRequest::SaveGameState { cell, frame } => {
                    let checksum = world.checksum();
                    if let Some(last) = self.recent.back_mut() {
                        last.checksum = checksum;
                    }
                    cell.save(frame, Some(world.clone()), Some(checksum.into()));
                }
                GgrsRequest::LoadGameState { cell, frame } => {
                    *world = cell.load().expect("every saved tick has its world");
                    self.recent.truncate(frame as usize - self.taken);
                    rolled_back = true;
                }
                GgrsRequest::AdvanceFrame { inputs } => {
                    let inputs = inputs
                        .iter()
                        .map(|(input, _)| PlayerInput::from_bytes(input.0));
                    let inputs: Vec<_> = inputs.collect();
                    world.advance(&inputs);
                    self.recent.push_back(FinalTick {
                        inputs,
                        checksum: 0,
                    });
                    steps += 1;
                }
            }
        }
        if rolled_back {
            // The new tick, if there is one, comes last.
            let depth = steps - u64::from(stepped);
            self.stats.rollbacks += 1;
            self.stats.resimulated += depth;
            self.stats.deepest = self.stats.deepest.max(depth);
        }
    }

    fn collect_events(&mut self) {
        for event in self.ggrs.events() {
            self.events.push(match event {
                GgrsEvent::Synchronized { .. } => Event::Connected,
                GgrsEvent::NetworkInterrupted {
                    disconnect_timeout, ..
                } => Event::Interrupted {
                    disconnect_in: Duration::from_millis(disconnect_timeout as u64),
                },
                GgrsEvent::NetworkResumed { .. } => Event::Resumed,
                GgrsEvent::Disconnected { .. } => Event::Disconnected,
                GgrsEvent::DesyncDetected {
                    frame,
                    local_checksum,
                    remote_checksum,
                    ..
                } if !self.desynced => {
                    self.desynced = true;
                    Event::Desync {
                        tick: frame as u64,
                        ours: local_checksum as u64,
                        theirs: remote_checksum as u64,
                    }
                }
                // `tick_scale` covers the wait recommendation.
                GgrsEvent::DesyncDetected { .. }
                | GgrsEvent::Synchronizing { .. }
                | GgrsEvent::WaitRecommendation { .. } => continue,
            });
        }
    }

    /// Everything that happened since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// How much longer than 1/60 s the next tick should take. The player who
    /// is ahead slows down a little, so that both see equally few rollbacks.
    pub fn tick_scale(&self) -> f32 {
        if self.ggrs.frames_ahead() > 0 {
            1.1
        } else {
            1.0
        }
    }

    /// Round trip to the other player; `None` for the first second.
    pub fn ping(&self) -> Option<Duration> {
        let stats = self
            .ggrs
            .network_stats(PLAYERS - 1 - self.setup.player)
            .ok()?;
        Some(Duration::from_millis(stats.ping as u64))
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }
}

/// Drops the camera yaw while the stick is neutral, where it means nothing.
/// A camera that turns by itself would otherwise make every tick's input
/// different, and every prediction wrong.
pub(crate) fn settled(mut input: PlayerInput) -> PlayerInput {
    if input.stick_x == 0 && input.stick_y == 0 {
        input.camera_yaw = 0;
    }
    input
}
