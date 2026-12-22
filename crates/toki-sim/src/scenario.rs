//! Scripted inputs for determinism tests and cross-platform traces.
//!
//! The inputs come from a fixed-seed [`EmRandom`], so every platform feeds the
//! sim exactly the same sequence without storing a recording.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::bac::{
    BacAnimation, BacBcmCallback, BacEntry, BacFile, BacItemHeader, BacMovement, BacTypeItems,
};
use toki_formats::bcm::BcmFile;
use toki_formats::ean::KeyframeTrack;

use crate::command::dir;
use crate::input::{PlayerInput, buttons, pad};
use crate::mob_action::{AnimBank, BacSet, ClipMotion, anim_flags, slot};
use crate::mob_state::cmn;
use crate::rng::EmRandom;
use crate::stage_mesh::StageMesh;
use crate::terrain::Terrain;
use crate::{BattleWorld, BcmSet, SpawnTransform};

/// Pad buttons the scenario presses at random, through the default layout
/// ([`crate::pad::PadLayout::xv2_default`]): LT is tapped and held (step,
/// boost dash, and with RT the ultimate menu), plus every button the
/// share states or the demo BCM read.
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
        // No other actions for the air or for a target.
        b[o + 0x2a..o + 0x2e].fill(0xff);
        b[o + 0x30..o + 0x34].copy_from_slice(&s.sibling.map_or(0, off).to_le_bytes());
        b[o + 0x34..o + 0x38].copy_from_slice(&s.child.map_or(0, off).to_le_bytes());
        b[o + 0x38..o + 0x3c].copy_from_slice(&s.looped.map_or(0, off).to_le_bytes());
        b[o + 0x4c..o + 0x50].copy_from_slice(&s.receiver.to_le_bytes());
    }
    BcmFile::parse(&b).expect("synthetic BCM must parse")
}

/// A small command tree that exercises every trigger kind: a light string
/// (L, L, L), a directional heavy, a charged heavy with a loop node, a
/// released ki blast and a boost-modified light.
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
        // 7: boost + light (multi-button)
        BcmSpec {
            buttons: buttons::BOOST | buttons::LIGHT,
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

/// Movement parameters of [`demo_bac`], as a BAC header holds them (see
/// `crate::mob_action::MoveParams`). Made up.
const DEMO_PARAMS: [f32; 12] = [
    -0.01, 0.4, -0.015, 0.3, -0.2, -0.0125, 4.0, 4.0, 6.0, 0.25, 1.5, 12.0,
];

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
                    flags: 1,
                    vel: [0.0, 0.0, -0.3],
                    accel: [0.0, 0.0, 0.03],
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
        header_floats: DEMO_PARAMS,
        entries,
    }
}

/// One [`demo_cmn_bac`] action: its clip length, whether it loops, and how
/// far `b_C_Base` travels per frame (character space, `-Z` forward).
fn demo_cmn_motion(id: i32) -> (u32, bool, [f32; 3]) {
    let side = |x: f32| [x, 0.0, 0.0];
    let fwd = |z: f32| [0.0, 0.0, -z];
    match id {
        cmn::MOVE_GROUND => (30, true, fwd(0.15)),
        cmn::MOVE_AIR => (30, true, fwd(0.25)),
        0x04 => (30, true, fwd(-0.2)),
        0x05 => (30, true, side(0.2)),
        0x06 => (30, true, side(-0.2)),
        cmn::BOOST_START => (10, false, fwd(0.3)),
        cmn::BOOST_LOOP => (30, true, fwd(0.5)),
        // Each jump's middle phase, which lasts until the ground.
        0x1a | 0x1f | 0x24 => (30, true, [0.0; 3]),
        cmn::BOOST_STOP => (12, false, fwd(0.1)),
        0x0d | 0x0e => (15, false, fwd(0.4)),
        0x0f | 0x10 => (15, false, fwd(-0.4)),
        0x11 | 0x12 => (15, false, side(0.4)),
        0x13 | 0x14 => (15, false, side(-0.4)),
        cmn::RISE => (30, true, [0.0, 0.1, 0.0]),
        cmn::FALL => (30, true, [0.0, -0.1, 0.0]),
        0x00 | 0x01 | 0x37 | 0x3a => (60, true, [0.0; 3]),
        _ => (20, false, [0.0; 3]),
    }
}

/// A `CMN.bac` stand-in for worlds without game data: entries 0..0x40,
/// each one animation from [`demo_cmn_anims`] with root motion on all axes.
/// The speeds are made up; they only give the share states something to
/// move.
pub fn demo_cmn_bac() -> BacFile {
    let entries = (0..0x40)
        .map(|i| {
            let (frames, looping, _) = demo_cmn_motion(i as i32);
            BacEntry {
                index: i,
                flags: 0,
                unk06: 0,
                types: vec![BacTypeItems::Animation(vec![BacAnimation {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: if looping { i16::MAX } else { frames as i16 },
                        unk04: 0,
                        cond_flags: 0,
                    },
                    ean_type: 0,
                    ean_index: i as i16,
                    flags: anim_flags::MOVE_MASK,
                    frame_start: 0,
                    frame_end: -1,
                    frame_loop: if looping { 0 } else { -1 },
                    unk16: 0,
                    speed: 1.0,
                    blend_weight: 1.0,
                    blend_time: 0.0,
                }])],
            }
        })
        .collect();
    BacFile {
        header_floats: [0.0; 12],
        entries,
    }
}

/// The clips [`demo_cmn_bac`] plays: `b_C_Base` moving at a constant speed.
pub fn demo_cmn_anims() -> AnimBank {
    AnimBank {
        clips: (0..0x40)
            .map(|i| {
                let (frames, _, per_frame) = demo_cmn_motion(i);
                let last = frames - 1;
                let end = per_frame.map(|v| v * last as f32);
                Some(ClipMotion {
                    frame_count: frames,
                    base: Some(KeyframeTrack {
                        frames: vec![0, last],
                        values: vec![[0.0, 0.0, 0.0, 1.0], [end[0], end[1], end[2], 1.0]],
                    }),
                })
            })
            .collect(),
    }
}

/// [`demo_bac`] as the character BAC plus [`demo_cmn_bac`] and its clips.
pub fn demo_bac_set() -> BacSet {
    let mut set = BacSet::with_chara(demo_bac());
    set.slots[slot::CMN] = Some(demo_cmn_bac());
    set.cmn_anims = Some(demo_cmn_anims());
    // The demo keeps its movement actions in the CMN slot.
    set.share_base = crate::mob_action::SLOT_BASE_IDS[slot::CMN];
    set
}

/// A small walled stage with something of each kind a real one has: a ground
/// plane, four walls and a lid, a ramp onto a platform with a room below it,
/// a leaning rock and a pillar. Made up; no game data.
pub fn demo_stage() -> StageMesh {
    let v = Vec3::new;
    // Corner and two edges of a parallelogram.
    let quads = [
        (v(-20.0, 0.0, -20.0), v(0.0, 0.0, 40.0), v(40.0, 0.0, 0.0)),
        (v(-20.0, 15.0, -20.0), v(0.0, 0.0, 40.0), v(40.0, 0.0, 0.0)),
        (v(-20.0, 0.0, -20.0), v(0.0, 15.0, 0.0), v(40.0, 0.0, 0.0)),
        (v(-20.0, 0.0, 20.0), v(0.0, 15.0, 0.0), v(40.0, 0.0, 0.0)),
        (v(-20.0, 0.0, -20.0), v(0.0, 15.0, 0.0), v(0.0, 0.0, 40.0)),
        (v(20.0, 0.0, -20.0), v(0.0, 15.0, 0.0), v(0.0, 0.0, 40.0)),
        // Ramp, platform, and the platform's front wall beside the ramp.
        (v(4.0, 0.0, -6.0), v(0.0, 0.0, 6.0), v(6.0, 3.5, 0.0)),
        (v(10.0, 3.5, -10.0), v(0.0, 0.0, 14.0), v(8.0, 0.0, 0.0)),
        (v(10.0, 0.0, -10.0), v(0.0, 3.5, 0.0), v(0.0, 0.0, 4.0)),
        // Rock leaning past the slope limit.
        (v(-12.0, 0.0, -8.0), v(1.5, 6.0, 1.0), v(-2.0, 0.0, 9.0)),
        // Pillar.
        (v(-1.0, 0.0, -1.0), v(0.0, 9.0, 0.0), v(2.0, 0.0, 0.5)),
        (v(1.0, 0.0, -0.5), v(0.0, 9.0, 0.0), v(-0.5, 0.0, 2.0)),
        (v(0.5, 0.0, 1.5), v(0.0, 9.0, 0.0), v(-2.0, 0.0, -0.5)),
        (v(-1.5, 0.0, 1.0), v(0.0, 9.0, 0.0), v(0.5, 0.0, -2.0)),
    ];
    let triangles = quads
        .into_iter()
        .flat_map(|(a, p, q)| [[a, a + p, a + p + q], [a, a + p + q, a + q]]);
    StageMesh::new(triangles).expect("the demo stage has triangles")
}

/// The scripted fight's world: demo commands and actions, in the training
/// arena or in [`demo_stage`].
pub fn demo_world(walled: bool) -> BattleWorld {
    let mut world = BattleWorld::new_training_arena();
    if walled {
        let spawn = |name: &str| {
            let z = if name.starts_with("VS_INIT_POS_A") {
                12.0
            } else {
                -12.0
            };
            Some(SpawnTransform {
                position: Vec3::new(0.0, 0.0, z),
                forward: Vec3::new(0.0, 0.0, -z),
            })
        };
        world.apply_stage(Terrain::Mesh(demo_stage()), 40.0, 30.0, spawn);
    } else {
        world.init_positions(false, |_| None);
    }
    let bcm = Arc::new(BcmSet::with_base(demo_bcm()));
    let bac = Arc::new(demo_bac_set());
    for f in &mut world.fighters {
        f.set_bcm(Arc::clone(&bcm));
        f.set_bac(Arc::clone(&bac));
    }
    world
}
