//! Scripted fights recorded and played back.

use toki_net::Controls;
use toki_net::replay::{
    Playback, Recorder, Replay, ReplayError, ReplayFighter, ReplaySetup, ReplayTick, SNAPSHOT_TICKS,
};
use toki_sim::demo::INTRO_TICKS;
use toki_sim::scenario::{ScriptedInputs, demo_brawl, demo_team_brawl, demo_world};
use toki_sim::{AiChoice, BattleWorld, CameraStick, Ending, FlickAssist, PlayerInput, Simulation};

const SECOND: usize = 60;

fn setup() -> ReplaySetup {
    let mut controls = vec![Controls::default(), Controls::default()];
    controls[0].flick_assist = FlickAssist::Lenient;
    controls[1].homebrew.keep_strafing = true;
    ReplaySetup {
        stage: "BFcel".to_owned(),
        seed: 99,
        player: 1,
        controls,
        ending: None,
        ai: vec![None; 2],
        fighters: None,
        teams: vec![1, 1],
    }
}

fn start(setup: &ReplaySetup) -> BattleWorld {
    let mut world = demo_brawl();
    setup.apply(&mut world);
    world
}

/// A recorded fight, and the checksum before the first tick and after each.
fn record(ticks: usize) -> (Vec<u8>, Vec<u64>) {
    let setup = setup();
    record_fight(start(&setup), &setup, 5, ticks)
}

fn record_fight(
    mut world: BattleWorld,
    setup: &ReplaySetup,
    script: u32,
    ticks: usize,
) -> (Vec<u8>, Vec<u64>) {
    let mut script = ScriptedInputs::new(script, world.fighters.len());
    let mut file = Vec::new();
    let mut recorder = Recorder::new(&mut file, setup).unwrap();
    let mut checksums = vec![world.checksum()];
    for i in 0..ticks {
        let inputs = script.next_tick();
        world.advance(&inputs);
        checksums.push(world.checksum());
        recorder
            .record(ReplayTick {
                inputs,
                look: CameraStick {
                    stick: (0.25, -1.0),
                    mouse: (i as f32, 0.5),
                },
                camera_reset: i % 7 == 0,
                checksum: world.checksum(),
            })
            .unwrap();
    }
    assert_eq!(recorder.len(), ticks);
    (file, checksums)
}

/// Plays `ticks` more. The view of a snapshot is the tick it was taken at.
fn play(playback: &mut Playback<usize>, world: &mut BattleWorld, ticks: usize) {
    for _ in 0..ticks {
        let at = playback.position();
        assert!(playback.advance(world, || at).is_some());
    }
}

#[test]
fn a_playback_is_the_recorded_fight() {
    let (file, checksums) = record(20 * SECOND);
    let replay = Replay::decode(&file).unwrap();
    assert!(replay.same_sim);
    assert_eq!(replay.setup, setup());
    assert_eq!(replay.ticks[3].look.mouse, (3.0, 0.5));
    assert_eq!(replay.ticks[3].look.stick, (0.25, -1.0));
    assert!(replay.ticks[7].camera_reset && !replay.ticks[8].camera_reset);

    let mut world = start(&replay.setup);
    let mut playback = Playback::new(replay);
    for expected in &checksums[1..] {
        play(&mut playback, &mut world, 1);
        assert_eq!(world.checksum(), *expected);
    }
    assert_eq!(playback.differs_at(), None);
    // The end stays the end.
    assert_eq!(playback.advance(&mut world, || 0), None);
    assert_eq!(world.checksum(), *checksums.last().unwrap());
}

#[test]
fn rewinding_goes_to_snapshots() {
    let (file, checksums) = record(2 * SNAPSHOT_TICKS + 2 * SECOND);
    let replay = Replay::decode(&file).unwrap();
    let mut world = start(&replay.setup);
    let mut playback = Playback::new(replay);
    assert_eq!(playback.rewind(&mut world), None, "nothing to go back to");

    // (Ticks to play on, where a rewind then goes to.)
    for (ticks, to) in [
        // Within the first second there is no earlier snapshot.
        (30, 0),
        (SNAPSHOT_TICKS - 1, 0),
        // Just as the second part begins, and just before its first second
        // is over.
        (SNAPSHOT_TICKS, 0),
        (SNAPSHOT_TICKS + SECOND - 1, 0),
        (SNAPSHOT_TICKS + SECOND, SNAPSHOT_TICKS),
        (SNAPSHOT_TICKS + 2 * SECOND, 2 * SNAPSHOT_TICKS),
        // Pressing again right away.
        (0, SNAPSHOT_TICKS),
        (0, 0),
        (0, 0),
    ] {
        play(&mut playback, &mut world, ticks);
        assert_eq!(playback.rewind(&mut world), Some(to));
        assert_eq!(playback.position(), to);
        assert_eq!(world.checksum(), checksums[to]);
    }
    // Played on from a snapshot, it is still the same fight.
    let rest = playback.len();
    play(&mut playback, &mut world, rest);
    assert_eq!(playback.differs_at(), None);
    assert_eq!(world.checksum(), *checksums.last().unwrap());
}

/// The recording starts with the first tick whose inputs count.
#[test]
fn the_entrance_is_not_in_the_file() {
    for ending in [Ending::Full, Ending::Online] {
        let setup = ReplaySetup {
            ending: Some(ending),
            ..setup()
        };
        let mut world = start(&setup);
        for _ in 0..INTRO_TICKS {
            world.advance(&[PlayerInput::default(); 2]);
        }
        assert!(world.is_in_intro());
        let (file, checksums) = record_fight(world, &setup, 5, 2 * SECOND);

        let replay = Replay::decode(&file).unwrap();
        assert_eq!(replay.setup, setup);
        let mut world = start(&setup);
        let mut playback = Playback::new(replay);
        play(&mut playback, &mut world, INTRO_TICKS);
        assert_eq!((playback.position(), world.checksum()), (0, checksums[0]));
        play(&mut playback, &mut world, 2 * SECOND);
        assert_eq!(playback.differs_at(), None);
        assert_eq!(world.checksum(), *checksums.last().unwrap());
        // A rewind goes to the fight, not to the entrance.
        assert_eq!(playback.rewind(&mut world), Some(0));
        assert_eq!(world.checksum(), checksums[0]);
    }
}

/// A battle of two teams, with everybody's inputs.
#[test]
fn a_team_battle_is_in_the_file() {
    let setup = ReplaySetup {
        controls: vec![Controls::default(); 6],
        ai: vec![None; 6],
        fighters: Some(vec![ReplayFighter::default(); 6]),
        teams: vec![3, 3],
        ..setup()
    };
    let start = || {
        let mut world = demo_team_brawl();
        setup.apply(&mut world);
        world
    };
    let (file, checksums) = record_fight(start(), &setup, 5, 5 * SECOND);
    let replay = Replay::decode(&file).unwrap();
    assert_eq!(replay.setup, setup);
    let mut playback = Playback::new(replay);
    let mut world = start();
    play(&mut playback, &mut world, 5 * SECOND);
    assert_eq!(playback.differs_at(), None);
    assert_eq!(world.checksum(), *checksums.last().unwrap());
}

/// Files from before teams could have any size (7), before there were teams (6), before they said who fights (5), battles had computer players (4), and before they had a
/// beginning and an end (3).
#[test]
fn older_versions_still_play() {
    let (mut file, checksums) = record(SECOND);
    // Before version 7 the lists had two entries, and did not say so: that of
    // the computer players before the last 11 bytes, and the controls after
    // the fingerprint, stage, seed and player.
    let mut size = u32::from_le_bytes(file[10..14].try_into().unwrap());
    // Version 8 added the two teams at the end.
    let end = 14 + size as usize;
    file.drain(end - 10..end);
    size -= 10;
    let mut seven = file.clone();
    seven[8] = 7;
    seven[10..14].copy_from_slice(&size.to_le_bytes());
    assert_eq!(Replay::decode(&seven).unwrap().setup, setup());
    let end = 14 + size as usize;
    for at in [end - 11 - 8, 14 + 8 + (8 + "BFcel".len()) + 4 + 1] {
        assert_eq!(file.drain(at..at + 8).next(), Some(2));
        size -= 8;
    }
    for (version, missing) in [(6, 0), (5, 1), (4, 11), (3, 12)] {
        let mut file = file.clone();
        file[8] = version;
        file[10..14].copy_from_slice(&(size - missing).to_le_bytes());
        let end = 14 + size as usize;
        file.drain(end - missing as usize..end);
        let replay = Replay::decode(&file).unwrap();
        assert_eq!(replay.setup, setup());
        let mut world = start(&replay.setup);
        let mut playback = Playback::new(replay);
        play(&mut playback, &mut world, SECOND);
        assert_eq!(world.checksum(), *checksums.last().unwrap());
    }
}

#[test]
fn the_computer_players_are_in_the_file() {
    let ai = vec![Some(AiChoice::Mode(0)), Some(AiChoice::Section(155))];
    let setup = ReplaySetup { ai, ..setup() };
    let (file, _) = record_fight(start(&setup), &setup, 5, 0);
    assert_eq!(Replay::decode(&file).unwrap().setup, setup);
}

#[test]
fn the_fighters_are_in_the_file() {
    let goku = ReplayFighter {
        character: "GOK".to_owned(),
        costume: 3,
        skills: Some([1, 2, 3, 4, 5000, 5001, 10000, 21000, -1]),
        supers: vec![204, 1240],
        awoken: Some(5),
        super_soul: Some(30),
        ..ReplayFighter::default()
    };
    let ann = ReplayFighter {
        character: "HUF".to_owned(),
        preset: 7,
        created: Some(vec![9; 350]),
        ..ReplayFighter::default()
    };
    let fighters = Some(vec![goku, ann]);
    let setup = ReplaySetup {
        fighters,
        ..setup()
    };
    let (file, _) = record_fight(start(&setup), &setup, 5, 0);
    assert_eq!(Replay::decode(&file).unwrap().setup, setup);
}

/// Going back to a time with projectiles in the air.
#[test]
fn a_snapshot_has_the_shots_in_flight() {
    let setup = setup();
    let mut world = demo_world(false);
    setup.apply(&mut world);
    // This script has a shot in flight at the second snapshot.
    let (file, checksums) = record_fight(world.clone(), &setup, 2, SNAPSHOT_TICKS + 5 * SECOND);
    let mut playback = Playback::new(Replay::decode(&file).unwrap());
    let end = playback.len();
    play(&mut playback, &mut world, end);
    assert_eq!(playback.rewind(&mut world), Some(SNAPSHOT_TICKS));
    assert!(!world.shots.is_empty(), "the script no longer shoots then");
    play(&mut playback, &mut world, end - SNAPSHOT_TICKS);
    assert_eq!(playback.differs_at(), None);
    assert_eq!(world.checksum(), checksums[end]);
}

#[test]
fn a_fight_that_goes_another_way_is_noticed() {
    let (file, _) = record(100);
    let mut replay = Replay::decode(&file).unwrap();
    replay.ticks[40].inputs[0].buttons ^= u32::MAX;
    let mut world = start(&replay.setup);
    let mut playback = Playback::new(replay);
    play(&mut playback, &mut world, 100);
    assert_eq!(playback.differs_at(), Some(40));
}

#[test]
fn cut_off_and_foreign_files() {
    let (file, _) = record(10);
    let whole = Replay::decode(&file).unwrap();
    let cut = Replay::decode(&file[..file.len() - 1]).unwrap();
    assert_eq!(cut.ticks, whole.ticks[..9]);

    let record_size = (file.len() - record(0).0.len()) / 10;
    for len in 0..file.len() - 10 * record_size {
        assert_eq!(Replay::decode(&file[..len]), Err(ReplayError::NotAReplay));
    }
    let mut newer = file.clone();
    newer[8] += 1;
    assert_eq!(Replay::decode(&newer), Err(ReplayError::Version(9)));
    let mut other_sim = file;
    other_sim[14] ^= 1;
    assert!(!Replay::decode(&other_sim).unwrap().same_sim);
}
