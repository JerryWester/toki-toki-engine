use toki_formats::ai::{AiCondition, AiMode, AiRule, AiSituation, SITUATION_COUNT};

use super::*;
use crate::Simulation;
use crate::checksum::checksum_of;
use crate::scenario::demo_brawl;
use crate::training::{AiStrength, CpuStatus, TrainingSettings};
use crate::{StageMesh, Terrain};

/// A rule for one order that always applies.
fn rule(order: i32, ints: [i32; 2]) -> AiRule {
    AiRule {
        name: String::new(),
        interrupts: false,
        is_disabled: false,
        conditions: [condition(0, -1, 0); 3],
        weight: 100,
        table: 0,
        order,
        ints,
        floats: [-1.0; 3],
        pause: -1.0,
        adds: 0,
        removes: 0,
        adds_after: 0,
        cooldown: 0.0,
        cooldown_id: -1,
    }
}

fn condition(who: i32, kind: i32, value: i32) -> AiCondition {
    AiCondition { who, kind, value }
}

fn only_if(mut rule: AiRule, who: i32, kind: i32, value: i32) -> AiRule {
    rule.conditions[0] = condition(who, kind, value);
    rule
}

fn setting(guard: i16) -> AiSetting {
    AiSetting {
        name: String::new(),
        ranges: [4.0, 10.0, 20.0],
        pause: [0, 0],
        recovery: 100,
        guard,
        just_guard: 0,
    }
}

/// The files of someone with these rules in mode 0, and these in the common
/// section 100, which mode 148 uses with a perfect guard.
fn files(own: Vec<AiRule>, common: Vec<AiRule>) -> AiData {
    let mode = |id, section, setting| AiMode {
        id,
        situations: [AiSituation {
            section,
            targets: -1,
            setting,
        }; SITUATION_COUNT],
    };
    AiData {
        own: AiRules {
            sections: vec![own],
        },
        common: Arc::new(AiRules {
            sections: vec![common],
        }),
        modes: Arc::new(AiModes {
            modes: vec![mode(0, 0, 0), mode(148, 100, 1), mode(777, 0, 1)],
        }),
        settings: Arc::new(AiSettings {
            settings: vec![setting(0), setting(100)],
        }),
        festival: 777,
    }
}

/// Two fighters this far apart, the second with these files.
fn world(data: AiData, distance: f32) -> BattleWorld {
    let mut world = demo_brawl();
    world.arena_radius = 1000.0;
    let feet = world.fighters[0].position;
    world.fighters[1].position = feet - Vec3::Z * distance;
    world.fighters[1].facing = Vec3::Z;
    world.fighters[0].facing = Vec3::NEG_Z;
    world.fighters[1].ai_data = Some(Arc::new(data));
    world
}

fn run(world: &mut BattleWorld, ticks: usize) {
    for _ in 0..ticks {
        world.advance(&[PlayerInput::default(); 2]);
    }
}

fn distance(world: &BattleWorld) -> f32 {
    let [one, two] = &world.fighters[..] else {
        panic!("two fighters");
    };
    one.position.distance(two.position)
}

#[test]
fn a_choice_as_numbers() {
    for choice in [AiChoice::Mode(0), AiChoice::Section(155)] {
        assert_eq!(AiChoice::from_bits(choice.to_bits()), Some(choice));
    }
    assert_eq!(AiChoice::from_bits((2, 0)), None);
}

#[test]
fn the_festival_has_two_exceptions() {
    let modes = ["GOK", "STN", "SIG"].map(festival_mode);
    assert_eq!(modes, [777, 666, 778]);
}

/// The game counts seconds there. With frames in their place, every attack of a
/// computer player ran into its first super attack.
#[test]
fn it_mashes_buttons_only_after_eight_seconds_of_a_skill() {
    let mut world = world(files(vec![rule(27, [0, 0])], Vec::new()), 30.0);
    world.set_ai(1, Some(AiChoice::Mode(0)));
    let mut ticks = 0;
    while !world.fighters[1]
        .command
        .is_held(crate::input::buttons::LIGHT)
    {
        world.fighters[1].state.id = MobStateId::Skill;
        run(&mut world, 1);
        ticks += 1;
        assert!(ticks < 1000);
    }
    assert_eq!(ticks, 480);
}

/// Level 199 is above every rung of the ladder.
#[test]
fn mode_0_goes_by_the_level_of_the_opponent() {
    let ladder = vec![
        only_if(rule(1, [130, -1]), 1, 56, 90),
        only_if(rule(1, [148, -1]), 1, 55, 90),
    ];
    let mut world = world(files(ladder, vec![rule(27, [60, -1])]), 10.0);
    world.set_ai(1, Some(AiChoice::Mode(0)));
    assert_eq!(world.fighters[1].ai.as_ref().unwrap().mode(), 0);
    run(&mut world, 3);
    let ai = world.fighters[1].ai.as_ref().unwrap();
    assert_eq!((ai.mode(), ai.order()), (148, 27));
    assert_eq!(ai.choice(), AiChoice::Mode(0));
    // The new mode has a perfect guard.
    assert!(world.fighters[1].perks.auto_guard);
}

#[test]
fn it_goes_to_its_target_until_that_is_near() {
    let rules = vec![
        only_if(rule(27, [60, -1]), 1, 2, 0),
        only_if(rule(3, [0, 0]), 1, 6, 0),
        only_if(rule(3, [0, 0]), 1, 7, 0),
        only_if(rule(3, [0, 0]), 1, 8, 0),
        only_if(rule(3, [0, 0]), 1, 9, 0),
    ];
    let mut world = world(files(rules, Vec::new()), 25.0);
    world.set_ai(1, Some(AiChoice::Mode(0)));
    run(&mut world, 5 * 60);
    assert!(distance(&world) < 5.0, "{} away", distance(&world));
    assert_eq!(world.fighters[1].ai.as_ref().unwrap().order(), 27);
}

#[test]
fn the_pad_of_a_computer_player_does_nothing() {
    let start = || {
        let mut world = world(files(vec![rule(2, [30, 0])], Vec::new()), 10.0);
        world.set_ai(1, Some(AiChoice::Mode(0)));
        world
    };
    let (mut alone, mut disturbed) = (start(), start());
    run(&mut alone, 60);
    let pad = PlayerInput {
        buttons: buttons::LIGHT,
        stick_y: 127,
        ..PlayerInput::default()
    };
    for _ in 0..60 {
        disturbed.advance(&[PlayerInput::default(), pad]);
    }
    assert_eq!(checksum_of(&alone), checksum_of(&disturbed));
    assert_ne!(alone.fighters[1].position.x, 0.0);
}

/// Attacks land, and a snapshot goes on in the same way.
#[test]
fn a_fight_is_deterministic() {
    let rules = vec![
        only_if(rule(65, [-1, -1]), 1, 2, 0),
        only_if(rule(104, [-1, -1]), 1, 2, 0),
        only_if(rule(98, [-1, -1]), 0, 10, 0),
        rule(3, [-1, 0]),
        rule(2, [20, -1]),
    ];
    let data = files(rules, Vec::new());
    let mut world = world(data.clone(), 12.0);
    world.fighters[0].ai_data = Some(Arc::new(data));
    // The stand-in attacks reach only as far as this.
    world.arena_radius = 1.5;
    for i in 0..2 {
        world.set_ai(i, Some(AiChoice::Mode(0)));
    }
    let mut hits = 0;
    for _ in 0..10 {
        let mut again = world.clone();
        for _ in 0..60 {
            world.advance(&[]);
            again.advance(&[]);
            hits += world.resolved_hits.len();
            assert_eq!(checksum_of(&world), checksum_of(&again));
        }
    }
    assert!(hits > 0);
}

/// Stuck at something, it goes to the nearest of the stage's markers.
#[test]
fn markers_help_around_walls() {
    let near = Vec3::new(5.0, 0.0, 3.0);
    let mut world = world(files(Vec::new(), Vec::new()), 10.0);
    world.ai_markers = [Vec3::new(50.0, 0.0, 0.0), near].into();
    let goes_to = |world: &mut BattleWorld, farthest| {
        let mut memory = Memory::new(0);
        memory.ints[0] = 3;
        let mut body = Body {
            target: Some(0),
            world,
            me: 1,
            stick: Vec3::ZERO,
            route: Route::default(),
        };
        let way = moves::way_to_marker(&mut memory, &mut body, farthest);
        assert!(body.stick.normalize().distance(way.with_y(0.0).normalize()) < 1e-3);
        way + body.own_feet()
    };
    assert!(goes_to(&mut world, false).distance(near) < 1e-3);
    assert!(goes_to(&mut world, true).x > 49.0);
    world.ai_markers = Arc::default();
    assert!(goes_to(&mut world, false).length() < 1e-3, "the middle");
}

/// Runs as in the game: by a movement item that follows the stick and turns the
/// body to it. The stand-in run goes straight ahead by its clip.
fn turn_while_running(fighter: &mut crate::Fighter) {
    use toki_formats::bac::{BacItemHeader, BacMovement, BacTypeItems};
    const STICK: u32 = 4;
    const TURN: u32 = 0x20;
    let mut bac = Arc::clone(fighter.mob_action.bac());
    let set = Arc::make_mut(&mut bac);
    set.cmn_anims = None;
    let common = set.slots[crate::mob_action::slot::CMN].as_mut().unwrap();
    for action in [0x02, 0x03] {
        let movement = BacTypeItems::Movement(vec![BacMovement {
            hdr: BacItemHeader {
                start_time: 0,
                duration: 255,
                unk04: 0,
                cond_flags: 0,
            },
            flags: STICK | TURN,
            vel: [0.0, 0.0, -0.2],
            accel: [0.0; 3],
        }]);
        common.entries[action].types.push(movement);
    }
    fighter.set_bac(bac);
}

/// A stage with a wall across, open at one end, and its mesh around that. The
/// fighters are on both sides of the wall.
fn walled_world() -> BattleWorld {
    use toki_formats::nav::NavMesh;
    // On foot: the stand-in dash does not turn.
    let mut world = world(files(vec![rule(3, [3, 0])], Vec::new()), 10.0);
    let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| [[a, b, c], [a, c, d]];
    let floor = |x: [f32; 2], z: [f32; 2]| {
        let at = |x, z| Vec3::new(x, 0.0, z);
        quad(
            at(x[0], z[0]),
            at(x[0], z[1]),
            at(x[1], z[1]),
            at(x[1], z[0]),
        )
    };
    let wall = |x: f32, y: f32| Vec3::new(x, y, 0.0);
    let wall = quad(
        wall(-60.0, -1.0),
        wall(-60.0, 40.0),
        wall(8.0, 40.0),
        wall(8.0, -1.0),
    );
    let stage = [floor([-60.0, 60.0], [-60.0, 60.0]), wall].concat();
    let mesh = StageMesh::new(stage).unwrap();
    world.apply_stage(Terrain::Mesh(mesh), 1000.0, 30.0, |_| None);
    // Squares of 8 m, without those that touch the wall. Smaller ones would
    // make more points than the AI looks at.
    let mut squares = Vec::new();
    for x in (-24..24).step_by(8) {
        for z in (-12..12).step_by(8) {
            if x >= 8 || z != -4 {
                let side = |at: i32| [at as f32, at as f32 + 8.0];
                squares.extend(floor(side(x), side(z)));
            }
        }
    }
    world.nav_mesh = Some(Arc::new(NavMesh::from_triangles(&squares)));
    for (f, z) in world.fighters.iter_mut().zip([6.0, -6.0]) {
        f.position = Vec3::new(-5.0, f.position.y, z);
    }
    turn_while_running(&mut world.fighters[1]);
    world.set_ai(1, Some(AiChoice::Mode(0)));
    world
}

#[test]
fn it_goes_around_a_wall() {
    let mut world = walled_world();
    run(&mut world, 5);
    assert!(world.fighters[1].ai.as_ref().unwrap().has_route());
    let mut farthest = f32::MIN;
    for _ in 0..600 {
        run(&mut world, 1);
        farthest = farthest.max(world.fighters[1].position.x);
        if distance(&world) < 4.0 {
            break;
        }
    }
    assert!(farthest > 8.0, "past the end of the wall: {farthest}");
    assert!(distance(&world) < 4.0, "{}", distance(&world));
    assert!(!world.fighters[1].ai.as_ref().unwrap().has_route());

    // Without a mesh it stands at the wall.
    let mut world = walled_world();
    world.nav_mesh = None;
    run(&mut world, 600);
    assert!(world.fighters[1].position.z < 0.0);
}

#[test]
fn routes_survive_a_rollback() {
    let mut world = walled_world();
    run(&mut world, 20);
    let saved = world.clone();
    run(&mut world, 200);
    let mut again = saved;
    run(&mut again, 200);
    assert_eq!(checksum_of(&world), checksum_of(&again));
    // The way is part of the state.
    let ai = again.fighters[1].ai.as_mut().unwrap();
    ai.route = Route::default();
    assert_ne!(checksum_of(&world), checksum_of(&again));
}

/// At once, but not in the middle of an attack.
#[test]
fn a_lost_target_is_found_again() {
    let mut world = world(files(Vec::new(), Vec::new()), 10.0);
    world.player_index = 1;
    world.fighters[1].lock_on = None;
    world.set_ai(1, Some(AiChoice::Mode(0)));
    run(&mut world, 1);
    assert_eq!(world.fighters[1].lock_on, Some(0));
    world.fighters[1].lock_on = None;
    run(&mut world, 1);
    assert_eq!(world.fighters[1].lock_on, Some(0));
}

/// The computer plays all but the first of these.
fn teams(teams: &[crate::Team], data: &AiData) -> BattleWorld {
    let mut world = BattleWorld::new_battle(teams);
    world.arena_radius = 1000.0;
    let data = Arc::new(data.clone());
    for i in 1..teams.len() {
        world.fighters[i].ai_data = Some(Arc::clone(&data));
        world.set_ai(i, Some(AiChoice::Mode(0)));
    }
    world
}

#[test]
fn turns_to_who_attacks_it_first() {
    use crate::Team::{Alpha, Beta};
    let data = files(Vec::new(), Vec::new());
    let mut world = teams(&[Alpha, Beta, Alpha], &data);
    world.fighters[0].position = Vec3::new(0.0, 1.5, 3.0);
    world.fighters[2].position = Vec3::new(0.0, 1.5, 20.0);
    world.fighters[1].lock_on = None;
    world.fighters[0].lock_on = Some(1);
    world.fighters[2].lock_on = Some(1);
    // Both aim at it: the first in the list, whatever the distance.
    assert_eq!(world.enemy_to_fight(1), Some(0));
    world.fighters[0].lock_on = None;
    assert_eq!(world.enemy_to_fight(1), Some(2));
    // One that has someone to fight is left to them.
    world.fighters[1].lock_on = Some(2);
    assert_eq!(world.enemy_to_fight(1), Some(0));
}

#[test]
fn half_of_a_team_helps_up_an_ally() {
    use crate::Team::{Alpha, Beta};
    let mut data = files(Vec::new(), Vec::new());
    let mode = &mut Arc::make_mut(&mut data.modes).modes[0];
    mode.situations[HELPS as usize].section = 100;
    let mut world = teams(&[Alpha, Beta, Alpha, Alpha, Alpha], &data);
    let helpers = |world: &BattleWorld| -> Vec<usize> {
        (2..5)
            .filter(|&i| world.fighters[i].lock_on == Some(0))
            .collect()
    };
    run(&mut world, 5);
    assert!(helpers(&world).is_empty());
    let fallen = &mut world.fighters[0];
    fallen.stats.ko = true;
    fallen.change_state(MobStateId::Dead);
    run(&mut world, 5);
    assert_eq!(helpers(&world), [2, 3]);
    assert_eq!(world.fighters[4].lock_on, Some(1));
    // Up again, so everyone goes back to the fight.
    world.fighters[0].stats.ko = false;
    world.fighters[0].change_state(MobStateId::Fw);
    run(&mut world, 5);
    assert!(helpers(&world).is_empty());
    assert_eq!(world.fighters[2].lock_on, Some(1));
}

/// `players` against enemies in a quest that lets one enemy fight at a time.
fn quest(players: usize, enemies: usize) -> BattleWorld {
    use crate::Team::{Alpha, Beta};
    let mut data = files(Vec::new(), Vec::new());
    for situation in [ALLY_WAITS, ENEMY_WAITS] {
        let mode = &mut Arc::make_mut(&mut data.modes).modes[0];
        mode.situations[situation as usize].section = 100;
    }
    let mut sides = vec![Alpha; players];
    sides.resize(players + enemies, Beta);
    let mut world = teams(&sides, &data);
    world.begin_quest(Arc::new(crate::QuestPlan {
        attackers: 1,
        ..Default::default()
    }));
    for enemy in players..players + enemies {
        world.fighters[enemy].lock_on = Some(0);
    }
    world
}

/// The situation of each fighter that a computer plays, one look later.
fn situations(world: &mut BattleWorld) -> Vec<i32> {
    let ais = (1..world.fighters.len()).map(|me| {
        let (data, mut ai) = {
            let f = &mut world.fighters[me];
            (f.ai_data.clone().unwrap(), f.ai.take().unwrap())
        };
        let mut body = Body {
            target: world.fighters[me].lock_on,
            world,
            me,
            stick: Vec3::ZERO,
            route: Route::default(),
        };
        ai.note_situation(&data, &mut body);
        let now = ai.memory.situation;
        world.fighters[me].ai = Some(ai);
        now
    });
    ais.collect()
}

#[test]
fn in_a_quest_one_enemy_fights_and_the_others_hang_back() {
    let mut world = quest(1, 2);
    // Nobody is aimed at: the first to look fights, and goes on with it.
    situations(&mut world);
    let now = situations(&mut world);
    assert_eq!(now.iter().filter(|s| **s == FIGHTS).count(), 1, "{now:?}");
    // Two against one hang back with the rules of the weakest modes.
    let waits = 1 + now.iter().position(|s| *s == ENEMY_WAITS).unwrap();
    assert!(world.fighters[waits].ai.as_ref().unwrap().memory.is_passive);
    // The one that is aimed at fights, and the other leaves it to them.
    world.fighters[0].lock_on = Some(waits);
    situations(&mut world);
    assert_eq!(situations(&mut world)[waits - 1], FIGHTS);
    assert_eq!(situations(&mut world)[2 - waits], ENEMY_WAITS);
}

#[test]
fn enemies_whose_own_targets_aim_at_them_all_fight() {
    let mut world = quest(2, 2);
    world.fighters[1].lock_on = Some(3);
    world.fighters[0].lock_on = Some(2);
    // One turns to the other player, who aims at it.
    world.fighters[3].lock_on = Some(1);
    situations(&mut world);
    assert_eq!(situations(&mut world)[1..], [FIGHTS, FIGHTS]);
    // Being aimed at by someone else does not count.
    world.fighters[3].lock_on = Some(0);
    assert_eq!(situations(&mut world)[2], ENEMY_WAITS);
    // Not in other battles.
    world.quest = None;
    assert_eq!(situations(&mut world)[2], FIGHTS);
}

#[test]
fn a_computer_that_is_out_assists_the_weakest_ally() {
    use crate::Team::{Alpha, Beta};
    use toki_formats::chara_stats::Assist;
    // Section 107 of the game's files: the ki blast button for ten minutes.
    let mut hold = rule(103, [2, 0]);
    hold.floats = [600.0, 0.0, -1.0];
    let mut data = files(Vec::new(), vec![hold]);
    let mode = &mut Arc::make_mut(&mut data.modes).modes[0];
    mode.situations[OUT as usize].section = 100;
    let mut world = teams(&[Alpha, Beta, Alpha, Alpha], &data);
    let assist = Assist::Attack(1.2);
    world.fighters[2].stats.assist = Some(assist);
    world.fighters[0].health *= 0.5;
    run(&mut world, 5);
    assert_eq!(world.fighters[2].assists(), None);
    world.fighters[2].knock_out();
    run(&mut world, 10);
    let mut ticks = 0;
    for _ in 0..300 {
        run(&mut world, 1);
        let given = world.fighters[2].assists();
        assert!(given.is_none_or(|g| g == (0, assist)));
        ticks += usize::from(given.is_some());
    }
    // Each press misses the tick after the last one.
    assert!(ticks > 270, "{ticks}");
    // Nobody is left to assist but the other one.
    world.fighters[0].knock_out();
    run(&mut world, 30);
    assert_eq!(world.fighters[2].lock_on, Some(3));
    world.fighters[2].stats.revival = world.fighters[2].stats.revive_energy;
    run(&mut world, 60);
    assert_eq!(world.fighters[2].assists(), None);
    assert_eq!(world.fighters[2].lock_on, Some(1));
}

#[test]
fn without_files_nobody_plays() {
    let mut world = demo_brawl();
    world.set_ai(1, Some(AiChoice::Mode(0)));
    assert_eq!(world.fighters[1].ai, None);
    assert_eq!(world.fighters[1].ai_control, None);
}

#[test]
fn training_mode_sets_the_strength() {
    let mut world = world(files(Vec::new(), Vec::new()), 10.0);
    let choice = |world: &BattleWorld| world.fighters[1].ai.as_ref().map(|ai| ai.choice());
    let mut set = |cpu| {
        world.set_training(TrainingSettings {
            cpu,
            ..TrainingSettings::default()
        });
        assert_eq!(world.fighters[0].ai, None);
        choice(&world)
    };
    assert_eq!(set(CpuStatus::Standing), None);
    for (strength, expected) in [
        (AiStrength::Weak, AiChoice::Section(132)),
        (AiStrength::Normal, AiChoice::Section(138)),
        (AiStrength::Strong, AiChoice::Section(146)),
        (AiStrength::SuperStrong, AiChoice::Section(155)),
        (AiStrength::Festival, AiChoice::Mode(777)),
    ] {
        assert_eq!(set(CpuStatus::Ai(strength)), Some(expected));
    }
    assert_eq!(set(CpuStatus::Guard), None);
}
