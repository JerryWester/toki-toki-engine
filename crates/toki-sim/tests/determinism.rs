//! Rollback determinism checks for the battle sim.
//!
//! These run natively and, in CI, on `wasm32-wasip1` under wasmtime. Run the
//! wasm half locally with:
//!
//! ```sh
//! CARGO_TARGET_WASM32_WASIP1_RUNNER=wasmtime cargo test -p toki-sim --target wasm32-wasip1
//! ```

use toki_formats::chara_stats::Assist;
use toki_sim::scenario::{ScriptedInputs, demo_brawl, demo_team_brawl, demo_world};
use toki_sim::{BattleWorld, FIGHTER_HALF_HEIGHT, Simulation, SyncTest};

const FRAMES: usize = 1200; // 20 seconds at 60 Hz.
const ROLLBACK_FRAMES: usize = 8;
/// The inputs of the sync test. This seed's fights have many shots that hit.
const SYNC_SEED: u32 = 8;

fn world() -> BattleWorld {
    demo_world(false)
}

/// Every frame, roll back 8 frames and re-simulate them; the checksums must
/// match the first simulation exactly.
#[test]
fn sync_test_rolls_back_every_frame() {
    for world in [demo_world(false), demo_world(true), demo_brawl()] {
        let mut inputs = ScriptedInputs::new(SYNC_SEED, 2);
        let mut test = SyncTest::new(world, ROLLBACK_FRAMES);
        for _ in 0..FRAMES {
            if let Err(desync) = test.advance(&inputs.next_tick()) {
                panic!("{desync}");
            }
        }
        assert_eq!(test.frame(), FRAMES as u64);
    }
}

/// The same with six fighters, who aim at each other in all ways, are knocked
/// out and help each other up.
#[test]
fn sync_test_with_teams() {
    let mut world = demo_team_brawl();
    for fighter in &mut world.fighters {
        fighter.health *= 0.2;
        fighter.stats.revive_speed *= 100.0;
        fighter.stats.assist = Some(Assist::Speed(1.4));
    }
    let mut inputs = ScriptedInputs::new(SYNC_SEED, 6);
    let mut test = SyncTest::new(world, ROLLBACK_FRAMES);
    let (mut fallen, mut revived, mut assisted) = (false, false, false);
    for frame in 0..FRAMES {
        let picks = inputs.next_tick().into_iter().enumerate();
        let inputs: Vec<_> = picks
            .map(|(i, input)| input.with_pick(Some((frame / 20 + i) % 6)))
            .collect();
        let was_out: Vec<_> = test.state().fighters.iter().map(|f| f.stats.ko).collect();
        if let Err(desync) = test.advance(&inputs) {
            panic!("{desync}");
        }
        for (fighter, was_out) in test.state().fighters.iter().zip(was_out) {
            fallen |= !was_out && fighter.stats.ko;
            revived |= was_out && !fighter.stats.ko;
            assisted |= fighter.assists().is_some();
        }
    }
    assert!(
        fallen && revived && assisted,
        "{fallen} {revived} {assisted}"
    );
}

/// Mashing for a minute never gets a fighter through the stage's walls, and
/// does run into them.
#[test]
fn walled_stage_holds_the_fighters() {
    let mut touched_wall = false;
    let mut stood_on_platform = false;
    // Seed 26 ends up on the platform; most fights stay on the floor.
    for seed in [1, 2, 3, 26] {
        let mut w = demo_world(true);
        let mut inputs = ScriptedInputs::new(seed, 2);
        for frame in 0..3600 {
            w.advance(&inputs.next_tick());
            for f in &w.fighters {
                let p = f.position;
                let side = 20.0 - f.body.radius;
                assert!(
                    p.x.abs() < side + 0.02 && p.z.abs() < side + 0.02,
                    "seed {seed} frame {frame}: {} at {p}",
                    f.name
                );
                let feet = p.y - FIGHTER_HALF_HEIGHT;
                assert!(
                    (0.0..=15.0 - f.body.height + 0.02).contains(&feet),
                    "seed {seed} frame {frame}: {} feet at {feet}",
                    f.name
                );
                touched_wall |= p.x.abs().max(p.z.abs()) > side - 0.02;
                stood_on_platform |= !f.airborne && (feet - 3.5).abs() < 0.01;
            }
        }
    }
    assert!(touched_wall);
    assert!(stood_on_platform);
}

/// Two independent runs of the same inputs agree on every frame.
#[test]
fn same_inputs_same_checksums() {
    let run = || {
        let mut w = world();
        let mut inputs = ScriptedInputs::new(7, 2);
        (0..FRAMES)
            .map(|_| {
                w.advance(&inputs.next_tick());
                w.checksum()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(run(), run());
}

/// The scenario must actually exercise the sim, or the checks above prove
/// nothing.
#[test]
fn scenario_moves_both_fighters() {
    let mut w = world();
    let start: Vec<_> = w.fighters.iter().map(|f| f.position).collect();
    let mut inputs = ScriptedInputs::new(1, 2);
    for _ in 0..FRAMES {
        w.advance(&inputs.next_tick());
    }
    for (f, s) in w.fighters.iter().zip(start) {
        assert!((f.position - s).length() > 1.0, "{} barely moved", f.name);
    }
}

/// Different inputs must change the checksum (guards against a checksum that
/// ignores the state).
#[test]
fn different_inputs_diverge() {
    let final_checksum = |seed| {
        let mut w = world();
        let mut inputs = ScriptedInputs::new(seed, 2);
        for _ in 0..120 {
            w.advance(&inputs.next_tick());
        }
        w.checksum()
    };
    assert_ne!(final_checksum(1), final_checksum(2));
}

/// The scripted mashing must actually commit commands, including combo
/// continuations, or the sync test above does not cover `Command`.
#[test]
fn scenario_commits_commands() {
    let mut w = world();
    let mut inputs = ScriptedInputs::new(1, 2);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..FRAMES {
        w.advance(&inputs.next_tick());
        for f in &w.fighters {
            if let Some(bac) = f
                .command
                .result()
                .is_valid()
                .then(|| f.command.result().bac_id())
                .flatten()
            {
                seen.insert(bac);
            }
        }
    }
    for bac in [10, 11, 20, 50] {
        assert!(
            seen.contains(&bac),
            "BAC {bac} never committed; saw {seen:?}"
        );
    }
}

/// Shots must fly and hit, or the sync test does not cover them.
#[test]
fn scenario_has_shots_in_flight() {
    let (mut flying, mut hits, mut beams) = (0, 0, 0);
    for mut w in [demo_world(false), demo_world(true), demo_brawl()] {
        let mut inputs = ScriptedInputs::new(SYNC_SEED, 2);
        for _ in 0..FRAMES {
            w.advance(&inputs.next_tick());
            flying += w.shots.len();
            beams += w.shots.iter().filter(|s| s.is_beam()).count();
            hits += w.hits.iter().filter(|h| h.shot.is_some()).count();
        }
    }
    assert!(
        flying > 500 && hits > 5 && beams > 50,
        "{flying} ticks of shots, {beams} of beams, {hits} hits"
    );
}

/// The brawl must land hits with every hitbox shape, or the sync test does
/// not cover hit detection.
#[test]
fn scenario_lands_hits() {
    let mut shapes = [0; 3];
    let mut w = demo_brawl();
    let mut inputs = ScriptedInputs::new(1, 2);
    for _ in 0..FRAMES {
        w.advance(&inputs.next_tick());
        for hit in &w.hits {
            shapes[hit.bdm_entry_id as usize % 3] += 1;
        }
    }
    assert!(shapes.iter().all(|&n| n > 0), "hits by shape: {shapes:?}");
}
