//! Prints one checksum per frame for the scripted scenario: first in the open
//! training arena, then in a walled stage with triangle collision, then in a
//! small ring where hits keep landing, and there also with three on each side.
//!
//! CI runs this natively and on `wasm32-wasip1`, then diffs the two outputs:
//! any difference means the sim rounds differently on the web build, which
//! would desync a browser player from a desktop player.
//!
//! ```sh
//! cargo run -p toki-sim --example sim_trace > native.txt
//! CARGO_TARGET_WASM32_WASIP1_RUNNER=wasmtime \
//!   cargo run -p toki-sim --example sim_trace --target wasm32-wasip1 > wasm.txt
//! diff native.txt wasm.txt
//! ```

use std::sync::Arc;

use toki_sim::scenario::{
    ScriptedInputs, demo_bac, demo_bcm, demo_brawl, demo_team_brawl, demo_world,
};
use toki_sim::{BacSet, BattleWorld, BcmSet, Simulation, SpawnTransform};

fn main() {
    let frames: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(3600);

    let mut world = BattleWorld::new_training_arena();
    world.init_positions(false, |_| None::<SpawnTransform>);
    let bcm = Arc::new(BcmSet::with_base(demo_bcm()));
    let bac = Arc::new(BacSet::with_chara(demo_bac()));
    for f in &mut world.fighters {
        f.set_bcm(Arc::clone(&bcm));
        f.set_bac(Arc::clone(&bac));
    }
    trace("open", world, frames);
    trace("walled", demo_world(true), frames);
    trace("brawl", demo_brawl(), frames);
    trace("teams", demo_team_brawl(), frames);
}

fn trace(name: &str, mut world: BattleWorld, frames: usize) {
    let mut inputs = ScriptedInputs::new(1, world.fighters.len());
    for frame in 1..=frames {
        world.advance(&inputs.next_tick());
        println!("{name} {frame} {:016x}", world.checksum());
    }
}
