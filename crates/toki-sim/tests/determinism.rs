//! Rollback determinism checks for the battle sim.
//!
//! These run natively and, in CI, on `wasm32-wasip1` under wasmtime. Run the
//! wasm half locally with:
//!
//! ```sh
//! CARGO_TARGET_WASM32_WASIP1_RUNNER=wasmtime cargo test -p toki-sim --target wasm32-wasip1
//! ```

use std::sync::Arc;

use toki_sim::scenario::{ScriptedInputs, demo_bac, demo_bcm};
use toki_sim::{BacSet, BattleWorld, BcmSet, Simulation, SpawnTransform, SyncTest};

const FRAMES: usize = 1200; // 20 seconds at 60 Hz.
const ROLLBACK_FRAMES: usize = 8;

fn world() -> BattleWorld {
    let mut world = BattleWorld::new_training_arena();
    world.init_positions(false, |_| None::<SpawnTransform>);
    let bcm = Arc::new(BcmSet::with_base(demo_bcm()));
    let bac = Arc::new(BacSet::with_chara(demo_bac()));
    for f in &mut world.fighters {
        f.set_bcm(Arc::clone(&bcm));
        f.set_bac(Arc::clone(&bac));
    }
    world
}

/// Every frame, roll back 8 frames and re-simulate them; the checksums must
/// match the first simulation exactly.
#[test]
fn sync_test_rolls_back_every_frame() {
    let mut inputs = ScriptedInputs::new(1, 2);
    let mut test = SyncTest::new(world(), ROLLBACK_FRAMES);
    for _ in 0..FRAMES {
        if let Err(desync) = test.advance(&inputs.next_tick()) {
            panic!("{desync}");
        }
    }
    assert_eq!(test.frame(), FRAMES as u64);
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
