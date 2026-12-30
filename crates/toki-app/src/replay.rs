//! Replays in the app: `TOKI_REPLAY` names a file to record the battle to
//! or, if the file is there already, to play back. See `docs/REPLAYS.md`.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use toki_formats::excac::Character;
use toki_formats::skill::OtherSkills;
use toki_net::replay::{Playback, Recorder, Replay, ReplayFighter, ReplaySetup, ReplayTick};
use toki_net::{Controls, Session};
use toki_render::vfx::battle::ShotEffects;
use toki_sim::{BattleWorld, CameraStick, CameraSystem, Ending, TICK_RATE_HZ};

use crate::controls::{ControlMode, ControlSettings};
use crate::select::Fighter;

/// Ticks a playback runs for each one it shows while fast-forwarding.
pub const FAST_FORWARD: usize = 3;

/// What a rewind brings back besides the battle.
#[derive(Clone)]
pub struct View {
    pub cameras: CameraSystem,
    /// The mode the cameras were in.
    pub mode: ControlMode,
    pub shot_effects: ShotEffects,
}

pub enum ReplayMode {
    /// Will record once the battle has loaded.
    ToRecord(PathBuf),
    Recording {
        path: PathBuf,
        recorder: Recorder<BufWriter<File>>,
        /// Camera input, and whether the camera was reset, of the online
        /// ticks that are not final yet. None for a tick that is left out.
        looks: VecDeque<Option<(CameraStick, bool)>>,
    },
    /// The recording could not go on.
    Failed,
    Playing(Box<Playback<View>>),
}

impl ReplayMode {
    /// Reads `TOKI_REPLAY` through `get`.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(path) = get("TOKI_REPLAY").filter(|v| !v.trim().is_empty()) else {
            return Ok(None);
        };
        let path = PathBuf::from(path.trim());
        let in_file = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Some(Self::ToRecord(path)));
            }
            Err(e) => return Err(in_file(&e)),
        };
        let replay = Replay::decode(&bytes).map_err(|e| in_file(&e))?;
        let fighters = replay.setup.fighters.iter().flatten();
        if fighters.map(restored).any(|fighter| fighter.is_none()) {
            return Err(in_file(&"its created character can't be read"));
        }
        log::info!(
            "replay: playing back {} ({}, stage {})",
            path.display(),
            clock(replay.ticks.len()),
            replay.setup.stage
        );
        if !replay.same_sim {
            log::warn!(
                "replay: recorded by a build that simulates battles differently; \
                 it will probably not go as it did"
            );
        }
        Ok(Some(Self::Playing(Box::new(Playback::new(replay)))))
    }

    /// The stage a playback needs.
    pub fn stage(&self) -> Option<&str> {
        match self {
            Self::Playing(playback) => Some(&playback.setup().stage),
            _ => None,
        }
    }

    /// The fighters a playback needs, if the file says who they are.
    pub fn fighters(&self) -> Option<Vec<Fighter>> {
        match self {
            Self::Playing(playback) => {
                let fighters = playback.setup().fighters.as_ref()?;
                fighters.iter().map(restored).collect()
            }
            _ => None,
        }
    }

    /// The player whose view a playback shows.
    pub fn player(&self) -> Option<usize> {
        match self {
            Self::Playing(playback) => Some(playback.setup().player),
            _ => None,
        }
    }

    /// Call with an offline battle freshly loaded on `stage` with `fighters`.
    pub fn begin(
        &mut self,
        stage: &str,
        fighters: &[Fighter],
        controls: &ControlSettings,
        world: &mut BattleWorld,
    ) {
        match self {
            Self::Playing(playback) => playback.setup().apply(world),
            Self::ToRecord(_) => {
                let setup = ReplaySetup {
                    stage: stage.to_owned(),
                    seed: world.rng.seed(),
                    player: 0,
                    controls: [controls.for_match(), Controls::default()],
                    ending: Some(Ending::Full),
                    ai: [None, Some(crate::OPPONENT)],
                    fighters: saved(fighters),
                };
                setup.apply(world);
                self.start(&setup);
            }
            Self::Recording { .. } | Self::Failed => {}
        }
    }

    fn start(&mut self, setup: &ReplaySetup) {
        let Self::ToRecord(path) = self else {
            return;
        };
        *self = match create(path, setup) {
            Ok(recorder) => {
                log::info!("replay: recording to {}", path.display());
                Self::Recording {
                    path: std::mem::take(path),
                    recorder,
                    looks: VecDeque::new(),
                }
            }
            Err(e) => {
                log::error!("replay: cannot record to {}: {e}", path.display());
                Self::Failed
            }
        };
    }

    /// Call after every [`Session::advance`] of the battle with `fighters`. `look` is the camera input, and
    /// whether the camera was reset, if there was a new tick. Ticks are
    /// recorded once no rollback can change them.
    pub fn record_online(
        &mut self,
        session: &mut Session,
        fighters: &[Fighter],
        world: &BattleWorld,
        look: Option<(CameraStick, bool)>,
    ) {
        if matches!(self, Self::ToRecord(_)) {
            self.start(&ReplaySetup {
                fighters: saved(fighters),
                ..session.setup().clone()
            });
        }
        let Self::Recording { looks, .. } = self else {
            return;
        };
        looks.extend(look.map(|look| counts(world).then_some(look)));
        let ticks: Vec<_> = (session.take_final_ticks().into_iter())
            .filter_map(|tick| {
                let (look, camera_reset) = looks.pop_front()??;
                Some(ReplayTick {
                    inputs: tick.inputs,
                    look,
                    camera_reset,
                    checksum: tick.checksum,
                })
            })
            .collect();
        for tick in ticks {
            self.record(tick);
        }
    }

    /// Adds a tick to the recording, if there is one.
    pub fn record(&mut self, tick: ReplayTick) {
        if let Self::Recording { path, recorder, .. } = self
            && let Err(e) = recorder.record(tick)
        {
            log::error!("replay: recording to {} stopped: {e}", path.display());
            *self = Self::Failed;
        }
    }

    /// One line for the title and the debug overlay.
    pub fn status(&self) -> String {
        match self {
            Self::ToRecord(_) => "about to record".to_owned(),
            Self::Recording { recorder, .. } => format!("recording {}", clock(recorder.len())),
            Self::Failed => "recording failed".to_owned(),
            Self::Playing(playback) => {
                let differs = playback.differs_at().map_or_else(String::new, |tick| {
                    format!(", not as recorded since {}", clock(tick))
                });
                format!(
                    "replay {} / {}{differs}",
                    clock(playback.position()),
                    clock(playback.len())
                )
            }
        }
    }
}

/// The fighters for a file, with a copy of created characters. Those can change
/// or be deleted after the battle.
fn saved(fighters: &[Fighter]) -> Option<[ReplayFighter; 2]> {
    let saved = |fighter: &Fighter| {
        let created = fighter.created.as_ref();
        ReplayFighter {
            character: fighter.code.clone(),
            costume: fighter.costume,
            preset: fighter.preset,
            created: created.and_then(|c| c.to_packet(fighter.preset as usize)),
            skills: fighter.others.ids,
            supers: fighter.others.supers.clone(),
            awoken: fighter.others.awoken,
            super_soul: fighter.super_soul,
        }
    };
    let [a, b] = fighters else {
        return None;
    };
    Some([saved(a), saved(b)])
}

/// The other way. `None` if there is a created character that can't be read.
fn restored(saved: &ReplayFighter) -> Option<Fighter> {
    let fighter = match &saved.created {
        Some(packet) => {
            let preset = saved.preset as usize;
            let character = Character::from_packet(packet, preset)?;
            Fighter::created(Arc::new(character), preset)
        }
        None => Fighter {
            preset: saved.preset,
            ..Fighter::new(&saved.character, saved.costume)
        },
    };
    Some(Fighter {
        others: OtherSkills {
            supers: saved.supers.clone(),
            awoken: saved.awoken,
            ids: saved.skills,
        },
        super_soul: saved.super_soul,
        ..fighter
    })
}

/// Whether the last tick of this battle belongs in a recording: from the first
/// one whose inputs count until there is nothing left to see.
pub fn counts(world: &BattleWorld) -> bool {
    !world.is_in_intro() && !world.is_over()
}

/// Never writes over a file.
fn create(path: &Path, setup: &ReplaySetup) -> std::io::Result<Recorder<BufWriter<File>>> {
    Recorder::new(BufWriter::new(File::create_new(path)?), setup)
}

/// A number of ticks as minutes and seconds.
pub fn clock(ticks: usize) -> String {
    let seconds = ticks / TICK_RATE_HZ as usize;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::avatar::Race;
    use toki_sim::demo::INTRO_TICKS;
    use toki_sim::scenario::{ScriptedInputs, demo_brawl};
    use toki_sim::{CameraStick, Simulation};

    fn open(path: &str) -> Result<Option<ReplayMode>, String> {
        ReplayMode::from_env(|name| (name == "TOKI_REPLAY").then(|| path.to_owned()))
    }

    #[test]
    fn the_same_name_records_and_then_plays_back() {
        let dir = std::env::temp_dir().join(format!("toki-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fight.replay");
        let name = path.to_str().unwrap();

        let mut mode = open(name).unwrap().unwrap();
        assert_eq!(mode.stage(), None);
        assert_eq!(mode.fighters(), None);
        let mut goku = Fighter::new("GOK", 1);
        goku.others = OtherSkills::parse("204,1240", "5").unwrap();
        goku.others.ids = Some([1, 2, 3, 4, 5000, 5001, 10000, 21000, -1]);
        goku.super_soul = Some(30);
        let mut character = Character::new("Ann", Race::Namekian);
        character.points[2] = 125;
        character.presets[3].skills[0] = 52;
        let ann = Fighter::created(Arc::new(character), 3);
        let fighters = [goku, ann];
        let mut world = demo_brawl();
        mode.begin("BFkoh", &fighters, &ControlSettings::default(), &mut world);
        let mut script = ScriptedInputs::new(3, 2);
        for _ in 0..INTRO_TICKS + 150 {
            let inputs: [_; 2] = script.next_tick().try_into().unwrap();
            world.step(&inputs);
            if !counts(&world) {
                continue;
            }
            mode.record(ReplayTick {
                inputs,
                look: CameraStick::default(),
                camera_reset: false,
                checksum: world.checksum(),
            });
        }
        assert_eq!(mode.status(), "recording 0:02");
        // Closing the game writes the rest.
        drop(mode);

        let mut mode = open(name).unwrap().unwrap();
        assert_eq!(mode.stage(), Some("BFkoh"));
        let mut again = demo_brawl();
        assert_eq!(mode.fighters(), Some(fighters.to_vec()));
        mode.begin("BFkoh", &[], &ControlSettings::default(), &mut again);
        let ReplayMode::Playing(playback) = &mut mode else {
            panic!("the file is there, so it plays back");
        };
        let view = || View {
            cameras: CameraSystem::new(Default::default()),
            mode: ControlMode::Fighter,
            shot_effects: ShotEffects::default(),
        };
        while playback.advance(&mut again, view).is_some() {}
        assert_eq!(again.checksum(), world.checksum());
        assert_eq!(mode.status(), "replay 0:02 / 0:02");

        // A file that is something else is left alone.
        std::fs::write(&path, "notes").unwrap();
        assert!(open(name).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"notes");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn off_unless_asked_for() {
        assert!(open(" ").unwrap().is_none());
        assert!(ReplayMode::from_env(|_| None).unwrap().is_none());
    }
}
