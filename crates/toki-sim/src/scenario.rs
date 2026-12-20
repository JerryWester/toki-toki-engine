//! Scripted inputs for determinism tests and cross-platform traces.
//!
//! The inputs come from a fixed-seed [`EmRandom`], so every platform feeds the
//! sim exactly the same sequence without storing a recording.

use toki_formats::bac::{
    BacAnimation, BacBcmCallback, BacEntry, BacFile, BacItemHeader, BacMovement, BacTypeItems,
};
use toki_formats::bcm::BcmFile;

use crate::command::dir;
use crate::input::{PlayerInput, buttons, pad};
use crate::rng::EmRandom;

/// Pad buttons the scenario presses at random, through the default layout
/// ([`crate::pad::PadLayout::xv2_default`]): LT is tapped and held (step,
/// boost dash, and with RT the ultimate menu), plus every button the
/// placeholder sim or the demo BCM reads.
const SCENARIO_BUTTONS: [u32; 10] = [
    pad::LT,
    pad::RB,
    pad::SOUTH,
    pad::LB,
    pad::WEST,
    pad::NORTH,
    pad::EAST,
    pad::RT,
    pad::RS,
    pad::EXTRA2,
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

/// One synthetic `#BCM` node for tests and scenarios.
#[derive(Debug, Default, Clone, Copy)]
pub struct BcmSpec {
    pub buttons: u32,
    pub dir: u32,
    /// `BcmHoldType` as stored (0 press edge, 2 held duration, ...).
    pub hold_type: u16,
    pub hold_frames: i16,
    pub receiver: i32,
    pub bac: i16,
    pub sibling: Option<usize>,
    pub child: Option<usize>,
    pub looped: Option<usize>,
}

/// Builds and parses `#BCM` bytes from `specs`; entry 0 is the root.
pub fn build_bcm(specs: &[BcmSpec]) -> BcmFile {
    const ENTRY: usize = 0x70;
    let mut b = vec![0u8; 0x10 + specs.len() * ENTRY];
    b[0..4].copy_from_slice(b"#BCM");
    b[8..12].copy_from_slice(&(specs.len() as u32).to_le_bytes());
    b[12..16].copy_from_slice(&0x10u32.to_le_bytes());
    let off = |i: usize| (0x10 + i * ENTRY) as u32;
    for (i, s) in specs.iter().enumerate() {
        let o = 0x10 + i * ENTRY;
        b[o + 0x04..o + 0x08].copy_from_slice(&s.dir.to_le_bytes());
        b[o + 0x08..o + 0x0c].copy_from_slice(&s.buttons.to_le_bytes());
        b[o + 0x0c..o + 0x0e].copy_from_slice(&s.hold_type.to_le_bytes());
        b[o + 0x14..o + 0x16].copy_from_slice(&s.hold_frames.to_le_bytes());
        b[o + 0x20..o + 0x22].copy_from_slice(&s.bac.to_le_bytes());
        b[o + 0x30..o + 0x34].copy_from_slice(&s.sibling.map_or(0, off).to_le_bytes());
        b[o + 0x34..o + 0x38].copy_from_slice(&s.child.map_or(0, off).to_le_bytes());
        b[o + 0x38..o + 0x3c].copy_from_slice(&s.looped.map_or(0, off).to_le_bytes());
        b[o + 0x4c..o + 0x50].copy_from_slice(&s.receiver.to_le_bytes());
    }
    BcmFile::parse(&b).expect("synthetic BCM must parse")
}

/// A small command tree that exercises every trigger kind: a light string
/// (L, L, L), a directional heavy, a charged heavy with a loop node, a
/// released ki blast and a step-modified light.
pub fn demo_bcm() -> BcmFile {
    build_bcm(&[
        // 0: root
        BcmSpec {
            child: Some(1),
            ..Default::default()
        },
        // 1: forward + heavy (flick)
        BcmSpec {
            buttons: buttons::HEAVY,
            dir: dir::CHARA_FWD | dir::FLICK,
            receiver: 1,
            bac: 30,
            sibling: Some(2),
            ..Default::default()
        },
        // 2: charged heavy (held 20 frames), loops at 8
        BcmSpec {
            buttons: buttons::HEAVY,
            hold_type: 2,
            hold_frames: 20,
            receiver: 1,
            bac: 40,
            sibling: Some(3),
            looped: Some(8),
            ..Default::default()
        },
        // 3: light -> 4
        BcmSpec {
            buttons: buttons::LIGHT,
            receiver: 1,
            bac: 10,
            sibling: Some(5),
            child: Some(4),
            ..Default::default()
        },
        // 4: light -> 9
        BcmSpec {
            buttons: buttons::LIGHT,
            receiver: 1,
            bac: 11,
            child: Some(9),
            ..Default::default()
        },
        // 5: heavy
        BcmSpec {
            buttons: buttons::HEAVY,
            receiver: 1,
            bac: 20,
            sibling: Some(6),
            ..Default::default()
        },
        // 6: ki blast on release
        BcmSpec {
            buttons: buttons::KIBLAST,
            hold_type: 3,
            receiver: 2,
            bac: 50,
            sibling: Some(7),
            ..Default::default()
        },
        // 7: step + light (multi-button)
        BcmSpec {
            buttons: buttons::STEP | buttons::LIGHT,
            receiver: 1,
            bac: 60,
            ..Default::default()
        },
        // 8: loop node for the charge (no children)
        BcmSpec::default(),
        // 9: third light
        BcmSpec {
            buttons: buttons::LIGHT,
            receiver: 1,
            bac: 12,
            ..Default::default()
        },
    ])
}

/// Length of every [`demo_bac`] action, in frames.
pub const DEMO_ACTION_LENGTH: i16 = 40;
/// First frame of every [`demo_bac`] action's combo cancel window.
pub const DEMO_CANCEL_FROM: i16 = 12;
/// Cancel categories the demo actions open: combo (0x100), skills
/// (0x200/0x400) and 0x800/0x1000 (`receiver_type` 7/8).
pub const DEMO_CANCEL_FLAGS: u32 = 0x100 | 0x200 | 0x400 | 0x800 | 0x1000;

/// A `_PLAYER.bac` stand-in for [`demo_bcm`] (and the unit tests' trees):
/// entries 0..64 are all 40-frame actions with a cancel window from frame
/// 12, and the forward-flick heavy (30) lunges forward for 10 frames.
pub fn demo_bac() -> BacFile {
    let hdr = |start: i16, duration: i16| BacItemHeader {
        start_time: start,
        duration,
        unk04: 0,
        cond_flags: 0,
    };
    let entries = (0..64)
        .map(|i| {
            let mut types = vec![
                BacTypeItems::Animation(vec![BacAnimation {
                    hdr: hdr(0, DEMO_ACTION_LENGTH),
                    ean_type: 5,
                    ean_index: i as i16,
                    flags: 0,
                    frame_start: 0,
                    frame_end: DEMO_ACTION_LENGTH,
                    frame_loop: -1,
                    unk16: 0,
                    speed: 1.0,
                    blend_weight: 1.0,
                    blend_time: 0.0,
                }]),
                BacTypeItems::BcmCallback(vec![BacBcmCallback {
                    hdr: hdr(DEMO_CANCEL_FROM, DEMO_ACTION_LENGTH - DEMO_CANCEL_FROM),
                    cancel_flags: DEMO_CANCEL_FLAGS,
                }]),
            ];
            if i == 30 {
                types.push(BacTypeItems::Movement(vec![BacMovement {
                    hdr: hdr(0, 10),
                    flags: 0,
                    vel: [0.0, 0.0, -20.0],
                    accel: [0.0, 0.0, 30.0],
                }]));
            }
            BacEntry {
                index: i,
                flags: 0,
                unk06: 0,
                types,
            }
        })
        .collect();
    BacFile {
        header_floats: [0.0; 12],
        entries,
    }
}
