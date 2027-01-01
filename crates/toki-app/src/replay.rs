//! Replays in the app. With Record Replays in the options, each match goes to
//! a file of its own. `TOKI_REPLAY` names a file to record the battle to or,
//! if the file is there already, to play back. See `docs/REPLAYS.md`.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::Arc;

use toki_formats::excac::Character;
use toki_formats::skill::OtherSkills;
use toki_net::replay::{
    Playback, Recorder, Replay, ReplayFighter, ReplaySetup, ReplayTick, team_sizes,
};
use toki_net::{Controls, FinalTick};
use toki_render::vfx::battle::ShotEffects;
use toki_sim::{BattleWorld, CameraStick, CameraSystem, Ending, TICK_RATE_HZ};

use crate::controls::{ControlMode, ControlSettings};
use crate::select::Fighter;
use crate::user_files::Place;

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

/// Where a recording goes.
pub enum Target {
    File(PathBuf),
    /// A new file in this folder, named after the time at which the match
    /// starts.
    Folder(PathBuf),
}

impl Target {
    /// The player's folder for replays, or the one that `TOKI_REPLAYS` names.
    pub fn of_player() -> Option<Self> {
        const PLACE: Place = Place {
            name: "replays",
            variable: "TOKI_REPLAYS",
            folders: ["APPDATA", "XDG_CONFIG_HOME"],
            home_folder: ".config",
        };
        PLACE.path(|name| std::env::var_os(name)).map(Self::Folder)
    }
}

/// The name of the replay of a match that starts now, in the player's time.
fn name_now() -> String {
    let now = jiff::ZonedDateTime::now();
    now.strftime("%Y-%m-%d_%H-%M-%S").to_string()
}

pub struct Recording {
    /// The file, or how it is called unless there is one of that name.
    path: PathBuf,
    /// Whether another name will do as well.
    is_numbered: bool,
    setup: ReplaySetup,
    /// From the first tick on. A match that is left before has no file.
    recorder: Option<Recorder<BufWriter<File>>>,
    /// Camera input, and whether the camera was reset, of the online
    /// ticks that are not final yet. None for a tick that is left out.
    looks: VecDeque<Option<(CameraStick, bool)>>,
}

impl Recording {
    fn new(target: &Target, setup: ReplaySetup) -> Self {
        let (path, is_numbered) = match target {
            Target::File(path) => (path.clone(), false),
            Target::Folder(folder) => (folder.join(format!("{}.replay", name_now())), true),
        };
        Self {
            path,
            is_numbered,
            setup,
            recorder: None,
            looks: VecDeque::new(),
        }
    }

    /// Never writes over a file. Two matches can start in the same second, in
    /// two windows.
    fn create(&mut self) -> std::io::Result<File> {
        if !self.is_numbered {
            return File::create_new(&self.path);
        }
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let first = self.path.clone();
        let name = first.file_stem().unwrap_or_default().to_string_lossy();
        for n in 2.. {
            match File::create_new(&self.path) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.path = first.with_file_name(format!("{name}_{n}.replay"));
                }
                result => return result,
            }
        }
        unreachable!("there is always another number")
    }

    fn record(&mut self, tick: ReplayTick) -> std::io::Result<()> {
        if self.recorder.is_none() {
            let file = BufWriter::new(self.create()?);
            self.recorder = Some(Recorder::new(file, &self.setup)?);
            log::info!("replay: recording to {}", self.path.display());
        }
        match &mut self.recorder {
            Some(recorder) => recorder.record(tick),
            None => Ok(()),
        }
    }
}

pub enum ReplayMode {
    /// Will record once the battle has loaded.
    ToRecord(Target),
    Recording(Box<Recording>),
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
                return Ok(Some(Self::ToRecord(Target::File(path))));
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

    /// How many of them are in each team.
    pub fn teams(&self) -> Option<Vec<usize>> {
        match self {
            Self::Playing(playback) => Some(playback.setup().teams.clone()),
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
                let count = world.fighters.len();
                let setup = ReplaySetup {
                    stage: stage.to_owned(),
                    seed: world.rng.seed(),
                    player: 0,
                    controls: (0..count)
                        .map(|i| match i {
                            0 => controls.for_match(),
                            _ => Controls::default(),
                        })
                        .collect(),
                    ending: Some(Ending::Full),
                    ai: (0..count)
                        .map(|i| (i > 0).then_some(crate::OPPONENT))
                        .collect(),
                    fighters: (fighters.len() == count).then(|| saved(fighters)),
                    teams: team_sizes(world),
                };
                setup.apply(world);
                self.start(setup);
            }
            Self::Recording(_) | Self::Failed => {}
        }
    }

    fn start(&mut self, setup: ReplaySetup) {
        if let Self::ToRecord(target) = self {
            *self = Self::Recording(Box::new(Recording::new(target, setup)));
        }
    }

    /// Call after every tick of the battle with `fighters`, with what
    /// [`crate::online::Online::finals`] says.
    /// `look` is the camera input, and whether the camera was reset, if there
    /// was a new tick. Ticks are recorded once no rollback can change them.
    pub fn record_online(
        &mut self,
        (setup, finals): (&ReplaySetup, Vec<FinalTick>),
        fighters: &[Fighter],
        world: &BattleWorld,
        look: Option<(CameraStick, bool)>,
    ) {
        if matches!(self, Self::ToRecord(_)) {
            self.start(ReplaySetup {
                fighters: (!fighters.is_empty()).then(|| saved(fighters)),
                ..setup.clone()
            });
        }
        let Self::Recording(recording) = self else {
            return;
        };
        let looks = &mut recording.looks;
        looks.extend(look.map(|look| counts(world).then_some(look)));
        let ticks: Vec<_> = (finals.into_iter())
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
        if let Self::Recording(recording) = self
            && let Err(e) = recording.record(tick)
        {
            let path = recording.path.display();
            log::error!("replay: cannot record to {path}: {e}");
            *self = Self::Failed;
        }
    }

    /// One line for the title and the debug overlay.
    pub fn status(&self) -> String {
        match self {
            Self::ToRecord(_) => "about to record".to_owned(),
            Self::Recording(recording) => {
                let ticks = recording.recorder.as_ref().map_or(0, Recorder::len);
                format!("recording {}", clock(ticks))
            }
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
fn saved(fighters: &[Fighter]) -> Vec<ReplayFighter> {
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
    fighters.iter().map(saved).collect()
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
        goku.others = OtherSkills::parse("204,1240", "1501", "5").unwrap();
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
            let inputs = script.next_tick();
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

    /// Two matches at once, and one that is left before it begins.
    #[test]
    fn each_match_gets_a_file_named_after_its_start() {
        let dir = std::env::temp_dir().join(format!("toki-matches-{}", std::process::id()));
        let replays = dir.join("replays");
        let tick = ReplayTick {
            inputs: vec![Default::default(); 2],
            look: CameraStick::default(),
            camera_reset: false,
            checksum: 0,
        };
        let begin = |name: Option<&str>| {
            let mut mode = ReplayMode::ToRecord(Target::Folder(replays.clone()));
            let mut world = demo_brawl();
            mode.begin("BFkoh", &[], &ControlSettings::default(), &mut world);
            if let (ReplayMode::Recording(recording), Some(name)) = (&mut mode, name) {
                recording.path.set_file_name(name);
            }
            mode
        };
        drop(begin(None));
        assert!(!dir.exists(), "nothing was fought");

        for _ in 0..3 {
            begin(Some("2026-12-30_04-25-13.replay")).record(tick.clone());
        }
        let files = std::fs::read_dir(&replays).unwrap();
        let mut names: Vec<_> = files
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["", "_2", "_3"].map(|n| format!("2026-12-30_04-25-13{n}.replay"))
        );
        for name in names {
            let replay = Replay::decode(&std::fs::read(replays.join(name)).unwrap()).unwrap();
            assert_eq!(replay.ticks, std::slice::from_ref(&tick));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_name_is_a_date_and_a_time() {
        let shape: String = (name_now().chars())
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        assert_eq!(shape, "0000-00-00_00-00-00");
    }

    #[test]
    fn off_unless_asked_for() {
        assert!(open(" ").unwrap().is_none());
        assert!(ReplayMode::from_env(|_| None).unwrap().is_none());
    }
}
