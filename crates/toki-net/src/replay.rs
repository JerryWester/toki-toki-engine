//! Recording battles to a file and playing them back.
//!
//! The sim is deterministic, so a replay holds only the setup and each tick's
//! inputs; playing it back runs the battle again. See `docs/REPLAYS.md`.
//!
//! A file is a magic number, a version and the length of the setup, then the
//! setup, then one record of [`RECORD_SIZE`] bytes per tick until the end of
//! the file. A recording that was cut off is a shorter replay.

use std::fmt;
use std::io::{self, Write};

use serde::{Deserialize, Serialize};
use toki_sim::demo::INTRO_TICKS;
use toki_sim::{AiChoice, BattleWorld, CameraStick, Ending, PlayerInput, Simulation};

use crate::setup::{Controls, WireControls, sim_fingerprint};
use crate::{PLAYERS, SKILL_SLOTS};

const MAGIC: [u8; 8] = *b"TOKIPLAY";
/// Bump when the setup or the records change shape.
const VERSION: u16 = 6;
/// The last version that did not say who fights.
const VERSION_WITHOUT_FIGHTERS: u16 = 5;
/// The last version without computer players.
const VERSION_WITHOUT_AI: u16 = 4;
/// The last one that knew no beginning and end either.
const VERSION_WITHOUT_DEMO: u16 = 3;
/// Magic, version and the setup's length.
const PREFIX_SIZE: usize = MAGIC.len() + 2 + 4;
/// Inputs, camera stick and mouse, camera reset, checksum.
const RECORD_SIZE: usize = PLAYERS * PlayerInput::WIRE_SIZE + 16 + 1 + 8;

const TICKS_PER_SECOND: usize = toki_sim::TICK_RATE_HZ as usize;
/// Ticks between two snapshots of a playback.
pub const SNAPSHOT_TICKS: usize = 30 * TICKS_PER_SECOND;
/// Rewinding this soon after a snapshot goes to the one before it.
const REWIND_AGAIN_TICKS: usize = TICKS_PER_SECOND;

/// A fighter as it is loaded for a battle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayFighter {
    /// The character's code and costume, and the set of skills that it was
    /// chosen with.
    pub character: String,
    pub costume: u32,
    pub preset: u32,
    /// All about a created character, so that the replay stays the same when
    /// its file is changed or deleted. This crate only keeps it.
    pub created: Option<Vec<u8>>,
    /// The ids of the skills in all slots and the number of the Super Soul,
    /// which count and not what the set says. A created character has its own.
    pub skills: Option<[i16; SKILL_SLOTS]>,
    pub super_soul: Option<u16>,
    /// Skills to try in the place of those, by the numbers of their files.
    pub supers: Vec<i16>,
    pub awoken: Option<i16>,
}

/// Everything but the inputs that the battle depends on, apart from the game
/// files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySetup {
    pub stage: String,
    pub seed: u32,
    /// The player at the recording machine, whose view a playback shows.
    pub player: usize,
    pub controls: [Controls; PLAYERS],
    /// How the battle ends, if it has a beginning and an end. The recording
    /// starts with the first tick whose inputs count.
    pub ending: Option<Ending>,
    /// The fighters that a computer plays, and how. Their inputs are not used.
    pub ai: [Option<AiChoice>; PLAYERS],
    /// Who fights, in the order of the players. Older files don't tell: then it
    /// is Goku against Vegeta.
    pub fighters: Option<[ReplayFighter; PLAYERS]>,
}

/// What [`WireReplaySetup::ending`] can be, by its number.
const ENDINGS: [Option<Ending>; 3] = [None, Some(Ending::Full), Some(Ending::Online)];

/// In [`WireReplaySetup::ai`]: a player plays this fighter.
const NO_AI: (u8, i32) = (u8::MAX, 0);

#[derive(Serialize, Deserialize)]
struct WireReplaySetup {
    sim: u64,
    stage: String,
    seed: u32,
    player: u8,
    controls: [WireControls; PLAYERS],
    /// Index into [`ENDINGS`].
    ending: u8,
    /// [`AiChoice::to_bits`], or [`NO_AI`].
    ai: [(u8, i32); PLAYERS],
    fighters: Option<[ReplayFighter; PLAYERS]>,
}

impl ReplaySetup {
    /// Applies the setup to a battle freshly loaded on its stage, both before
    /// recording and before playing back.
    pub fn apply(&self, world: &mut BattleWorld) {
        for (fighter, controls) in world.fighters.iter_mut().zip(&self.controls) {
            controls.apply(fighter);
        }
        world.reseed(self.seed);
        if let Some(ending) = self.ending {
            world.begin_demo(ending);
        }
        for (index, ai) in self.ai.iter().enumerate() {
            if ai.is_some() {
                world.set_ai(index, *ai);
            }
        }
    }
}

/// One tick of a replay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReplayTick {
    pub inputs: [PlayerInput; PLAYERS],
    /// How the player turned the camera, so that a playback shows the same
    /// view.
    pub look: CameraStick,
    /// The player put the camera back behind the fighter.
    pub camera_reset: bool,
    /// The world's checksum after the tick.
    pub checksum: u64,
}

impl ReplayTick {
    fn to_bytes(self) -> [u8; RECORD_SIZE] {
        let mut out = Vec::with_capacity(RECORD_SIZE);
        for input in self.inputs {
            out.extend(input.to_bytes());
        }
        let CameraStick { stick, mouse } = self.look;
        for v in [stick.0, stick.1, mouse.0, mouse.1] {
            out.extend(v.to_le_bytes());
        }
        out.push(u8::from(self.camera_reset));
        out.extend(self.checksum.to_le_bytes());
        out.try_into().expect("a record has a fixed size")
    }

    fn from_bytes(bytes: &[u8; RECORD_SIZE]) -> Self {
        let mut rest = &bytes[..];
        let inputs = std::array::from_fn(|_| PlayerInput::from_bytes(take(&mut rest)));
        let mut float = || f32::from_le_bytes(take(&mut rest));
        let look = CameraStick {
            stick: (float(), float()),
            mouse: (float(), float()),
        };
        let [reset] = take(&mut rest);
        Self {
            inputs,
            look,
            camera_reset: reset != 0,
            checksum: u64::from_le_bytes(take(&mut rest)),
        }
    }
}

/// The next `N` bytes of a record, whose size is known to be right.
fn take<const N: usize>(bytes: &mut &[u8]) -> [u8; N] {
    let (first, rest) = bytes.split_first_chunk().expect("a record has every field");
    *bytes = rest;
    *first
}

/// Why a file cannot be played back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayError {
    NotAReplay,
    Version(u16),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAReplay => write!(f, "not a replay, or cut off before the battle began"),
            Self::Version(v) => write!(
                f,
                "the replay has format version {v}, this build reads {VERSION}"
            ),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Writes a battle down while it is played.
pub struct Recorder<W: Write> {
    out: W,
    ticks: usize,
}

impl<W: Write> Recorder<W> {
    pub fn new(mut out: W, setup: &ReplaySetup) -> io::Result<Self> {
        let wire = WireReplaySetup {
            sim: sim_fingerprint(),
            stage: setup.stage.clone(),
            seed: setup.seed,
            player: setup.player as u8,
            controls: setup.controls.each_ref().map(Controls::to_wire),
            ending: (ENDINGS.iter())
                .position(|e| *e == setup.ending)
                .expect("ENDINGS lists every ending") as u8,
            ai: setup.ai.map(|ai| ai.map_or(NO_AI, AiChoice::to_bits)),
            fighters: setup.fighters.clone(),
        };
        let body = bincode::serialize(&wire).expect("a setup always serializes");
        out.write_all(&MAGIC)?;
        out.write_all(&VERSION.to_le_bytes())?;
        out.write_all(&(body.len() as u32).to_le_bytes())?;
        out.write_all(&body)?;
        out.flush()?;
        Ok(Self { out, ticks: 0 })
    }

    /// Adds a tick. Once a second everything so far is handed to the system,
    /// so a crash loses little.
    pub fn record(&mut self, tick: ReplayTick) -> io::Result<()> {
        self.out.write_all(&tick.to_bytes())?;
        self.ticks += 1;
        if self.ticks.is_multiple_of(TICKS_PER_SECOND) {
            self.out.flush()?;
        }
        Ok(())
    }

    /// Ticks recorded so far.
    pub fn len(&self) -> usize {
        self.ticks
    }

    pub fn is_empty(&self) -> bool {
        self.ticks == 0
    }
}

/// A recorded battle.
#[derive(Debug, Clone, PartialEq)]
pub struct Replay {
    pub setup: ReplaySetup,
    pub ticks: Vec<ReplayTick>,
    /// Whether this build's sim behaves like the one that recorded it. If
    /// not, the battle will probably go another way.
    pub same_sim: bool,
}

impl Replay {
    pub fn decode(bytes: &[u8]) -> Result<Self, ReplayError> {
        let prefix = bytes
            .first_chunk::<PREFIX_SIZE>()
            .ok_or(ReplayError::NotAReplay)?;
        let mut rest = &prefix[..];
        if take(&mut rest) != MAGIC {
            return Err(ReplayError::NotAReplay);
        }
        let version = u16::from_le_bytes(take(&mut rest));
        if !(VERSION_WITHOUT_DEMO..=VERSION).contains(&version) {
            return Err(ReplayError::Version(version));
        }
        let setup_size = u32::from_le_bytes(take(&mut rest)) as usize;
        let (setup, records) = bytes[PREFIX_SIZE..]
            .split_at_checked(setup_size)
            .ok_or(ReplayError::NotAReplay)?;
        let mut setup = setup.to_vec();
        if version == VERSION_WITHOUT_DEMO {
            setup.push(0);
        }
        if version <= VERSION_WITHOUT_AI {
            let none = bincode::serialize(&[NO_AI; PLAYERS]).expect("numbers always serialize");
            setup.extend(none);
        }
        if version <= VERSION_WITHOUT_FIGHTERS {
            let none = bincode::serialize(&None::<[ReplayFighter; PLAYERS]>);
            setup.extend(none.expect("nothing always serializes"));
        }
        let wire: WireReplaySetup =
            bincode::deserialize(&setup).map_err(|_| ReplayError::NotAReplay)?;
        let ending = *(ENDINGS.get(usize::from(wire.ending))).ok_or(ReplayError::NotAReplay)?;
        let player = usize::from(wire.player);
        if player >= PLAYERS {
            return Err(ReplayError::NotAReplay);
        }
        let [Some(p1), Some(p2)] = wire.controls.each_ref().map(Controls::from_wire) else {
            return Err(ReplayError::NotAReplay);
        };
        let mut ai = [None; PLAYERS];
        for (ai, bits) in ai.iter_mut().zip(wire.ai) {
            if bits != NO_AI {
                *ai = Some(AiChoice::from_bits(bits).ok_or(ReplayError::NotAReplay)?);
            }
        }
        let (records, _cut_off) = records.as_chunks::<RECORD_SIZE>();
        Ok(Self {
            setup: ReplaySetup {
                stage: wire.stage,
                seed: wire.seed,
                player,
                controls: [p1, p2],
                ending,
                ai,
                fighters: wire.fighters,
            },
            ticks: records.iter().map(ReplayTick::from_bytes).collect(),
            same_sim: wire.sim == sim_fingerprint(),
        })
    }
}

/// A replay being played. `V` is what the caller needs back after a rewind
/// besides the world, such as its cameras.
pub struct Playback<V> {
    replay: Replay,
    /// Ticks to go before the recording begins.
    intro_left: usize,
    /// Ticks played.
    at: usize,
    /// The battle at every multiple of [`SNAPSHOT_TICKS`] reached so far.
    snapshots: Vec<(BattleWorld, V)>,
    /// The first tick, counted from 0, that did not go as recorded.
    differs_at: Option<usize>,
}

impl<V: Clone> Playback<V> {
    pub fn new(replay: Replay) -> Self {
        Self {
            intro_left: replay.setup.ending.map_or(0, |_| INTRO_TICKS),
            replay,
            at: 0,
            snapshots: Vec::new(),
            differs_at: None,
        }
    }

    pub fn setup(&self) -> &ReplaySetup {
        &self.replay.setup
    }

    /// Runs the next tick on `world` and returns it, or `None` at the end.
    /// `world` starts as a loaded battle with the [`Self::setup`] applied.
    /// `view` gives the caller's part of a snapshot when one is due. What comes
    /// before the fight is not in the recording and not counted.
    pub fn advance(
        &mut self,
        world: &mut BattleWorld,
        view: impl FnOnce() -> V,
    ) -> Option<ReplayTick> {
        if self.intro_left > 0 {
            self.intro_left -= 1;
            let tick = ReplayTick {
                inputs: Default::default(),
                look: CameraStick::default(),
                camera_reset: false,
                checksum: 0,
            };
            world.advance(&tick.inputs);
            return Some(tick);
        }
        let tick = *self.replay.ticks.get(self.at)?;
        if self.at == self.snapshots.len() * SNAPSHOT_TICKS {
            self.snapshots.push((world.clone(), view()));
        }
        world.advance(&tick.inputs);
        if self.differs_at.is_none() && world.checksum() != tick.checksum {
            self.differs_at = Some(self.at);
        }
        self.at += 1;
        Some(tick)
    }

    /// Goes back to the last snapshot, or to the one before it within a
    /// second of the last. `None` if nothing has been played yet.
    pub fn rewind(&mut self, world: &mut BattleWorld) -> Option<V> {
        let mut index = self.at / SNAPSHOT_TICKS;
        if self.at % SNAPSHOT_TICKS < REWIND_AGAIN_TICKS {
            index = index.saturating_sub(1);
        }
        let (snapshot, view) = self.snapshots.get(index)?;
        *world = snapshot.clone();
        self.at = index * SNAPSHOT_TICKS;
        Some(view.clone())
    }

    /// Ticks played.
    pub fn position(&self) -> usize {
        self.at
    }

    /// Ticks in the replay.
    pub fn len(&self) -> usize {
        self.replay.ticks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.replay.ticks.is_empty()
    }

    /// The first tick, counted from 0, after which the battle was not the
    /// recorded one.
    pub fn differs_at(&self) -> Option<usize> {
        self.differs_at
    }
}
