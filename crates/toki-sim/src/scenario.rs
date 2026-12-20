//! Scripted inputs for determinism tests and cross-platform traces.
//!
//! The inputs come from a fixed-seed [`EmRandom`], so every platform feeds the
//! sim exactly the same sequence without storing a recording.

use crate::input::{PlayerInput, buttons};
use crate::rng::EmRandom;

/// Buttons the scenario presses at random. Covers every bit the placeholder
/// sim reads, plus a few it ignores (which must not change its state).
const SCENARIO_BUTTONS: [u32; 8] = [
    buttons::BOOST_DASH,
    buttons::GUARD,
    buttons::ASCEND,
    buttons::DESCEND,
    buttons::LIGHT,
    buttons::HEAVY,
    buttons::STEP,
    buttons::LOCK_ON,
];

/// Generates "mashing" input for `players` slots that holds each choice for a
/// random 1-30 ticks, like a person would.
#[derive(Debug, Clone)]
pub struct ScriptedInputs {
    rng: EmRandom,
    held: Vec<(PlayerInput, u32)>,
}

impl ScriptedInputs {
    pub fn new(seed: u32, players: usize) -> Self {
        Self {
            rng: EmRandom::new(seed),
            held: vec![(PlayerInput::default(), 0); players],
        }
    }

    pub fn next_tick(&mut self) -> Vec<PlayerInput> {
        let rng = &mut self.rng;
        self.held
            .iter_mut()
            .map(|(input, ticks_left)| {
                if *ticks_left == 0 {
                    let mut buttons = 0;
                    for bit in SCENARIO_BUTTONS {
                        if rng.next_u32().is_multiple_of(4) {
                            buttons |= bit;
                        }
                    }
                    *input = PlayerInput {
                        buttons,
                        stick_x: (rng.next_u32() >> 24) as u8 as i8,
                        stick_y: (rng.next_u32() >> 24) as u8 as i8,
                        camera_yaw: (rng.next_u32() >> 16) as u16,
                    };
                    *ticks_left = 1 + rng.next_u32() % 30;
                }
                *ticks_left -= 1;
                *input
            })
            .collect()
    }
}
