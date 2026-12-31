//! Scripted inputs for determinism tests and cross-platform traces.
//!
//! The inputs come from a fixed-seed [`EmRandom`], so every platform feeds the
//! sim exactly the same sequence without storing a recording.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::bac::{
    BacAnimation, BacBcmCallback, BacEntry, BacFile, BacHitbox, BacItemHeader, BacMovement,
    BacProjectile, BacTypeItems, projectile_flags,
};
use toki_formats::bcm::BcmFile;
use toki_formats::bdm::{BDM_ENTRY_SIZE, BDM_SUB_ENTRY_COUNT, BDM_SUB_ENTRY_SIZE, BdmFile};
use toki_formats::bsa::{
    BsaClash, BsaEffectStart, BsaEntry, BsaFile, BsaFrames, BsaHit, BsaItems, BsaMove, BsaShape,
    BsaVolume, Timed, entry_flags, move_flags, volume_flags,
};
use toki_formats::ean::{EanNode, KeyframeTrack};
use toki_formats::esk::{Bone, BoneTransform, Esk};

use crate::command::dir;
use crate::input::{PlayerInput, buttons, pad};
use crate::mob_action::{AnimBank, BacSet, ClipMotion, anim_flags, slot};
use crate::mob_state::cmn;
use crate::pose::Rig;
use crate::rng::EmRandom;
use crate::stage_mesh::StageMesh;
use crate::terrain::Terrain;
use crate::{BattleWorld, BcmSet, FIGHTER_HALF_HEIGHT, SpawnTransform};

/// Pad buttons the scenario presses at random, through the default layout
/// ([`crate::pad::PadLayout::xv2_default`]): LT is tapped and held (step,
/// boost dash, and with RT the ultimate menu), plus every button the
/// share states or the demo BCM read.
const SCENARIO_BUTTONS: [u32; 10] = [
    pad::LT,
    pad::LB,
    pad::SOUTH,
    pad::LS,
    pad::WEST,
    pad::NORTH,
    pad::EAST,
    pad::RT,
    pad::RB,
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
/// 12 and a hitbox ([`demo_hitbox`]), and the forward-flick heavy (30)
/// lunges forward for 10 frames.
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
                BacTypeItems::Hitbox(vec![demo_hitbox(i)]),
            ];
            if i == 30 {
                types.push(BacTypeItems::Movement(vec![BacMovement {
                    hdr: hdr(0, 10),
                    flags: 1,
                    vel: [0.0, 0.0, -0.3],
                    accel: [0.0, 0.0, 0.03],
                }]));
            }
            if let Some(entry) = demo_shot::entry_of(i) {
                types.push(BacTypeItems::Projectile(vec![BacProjectile {
                    hdr: hdr(8, 1),
                    skill_id: -1,
                    bsa_entry: entry,
                    direction_mode: 3,
                    offset: [0.0, 1.0, -0.5],
                    flags: projectile_flags::IN_SLOT,
                    ..Default::default()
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

/// Entries of [`demo_bsa`].
pub mod demo_shot {
    pub const BALL: usize = 0;
    pub const BEAM: usize = 1;
    pub const BLAST: usize = 2;

    /// What action `action` of [`super::demo_bac`] shoots.
    pub fn entry_of(action: usize) -> Option<i32> {
        match action {
            50 => Some(BALL as i32),
            60 => Some(BEAM as i32),
            _ => None,
        }
    }
}

/// A `CMN.bsa` stand-in with one of each: a ball that homes in and blows up on
/// contact, a beam that hits several times, and the explosion. Made up.
pub fn demo_bsa() -> BsaFile {
    fn at<T>(first: i16, last: i16, item: T) -> Vec<Timed<T>> {
        let frames = BsaFrames { first, last };
        vec![Timed { frames, item }]
    }
    let volume = |shape, flags| BsaVolume {
        shape,
        unk02: 0,
        flags,
        offset: [0.0; 3],
    };
    let hit = |shape, flags, hits, power| BsaHit {
        volume: volume(shape, flags),
        hits,
        attribute: 0,
        power,
        target_flags: 0,
        unk35: [0; 5],
        damage: 50,
        next_damage: 51,
        last_damage: 52,
    };
    let go = |flags, speed, rate| BsaMove {
        mode: 0,
        node: 0,
        flags,
        speed,
        dir: [0.0; 3],
        turn_rate: [rate; 3],
        far_distance: 0.0,
        near_distance: 0.0,
        max_angle: 0.0,
        min_angle: 0.0,
    };
    let entry = |flags, end, next_contact, sections| {
        Some(BsaEntry {
            unk00: 0,
            flags,
            unk14: 0,
            end,
            loop_start: 0,
            next: -1,
            next_stage: next_contact,
            next_hit: next_contact,
            next_ground: next_contact,
            offset: [0.0; 3],
            stage_effects: Vec::new(),
            stage_sounds: Vec::new(),
            sections,
        })
    };
    let shows = |effect_id| {
        let effect = BsaEffectStart {
            bank: 0,
            package_id: 0,
            effect_id,
            node: -1,
            flags: 0,
            offset: [0.0; 3],
        };
        BsaItems::EffectStart(at(0, 0, effect))
    };
    let ball = BsaShape::Sphere { radius: 0.4 };
    let beam = BsaShape::Capsule {
        radius: 0.5,
        from: [0.0; 3],
        to: [0.0; 3],
    };
    let blast = BsaShape::Sphere { radius: 1.5 };
    let blast_entry = demo_shot::BLAST as i16;
    let mut ball_moves = at(0, 0, go(move_flags::SPREAD, 25.0, 0.0));
    ball_moves[0].item.max_angle = 5.0;
    ball_moves.extend(at(4, 0, go(move_flags::HOMING_START, 60.0, 0.1)));
    BsaFile {
        entries: vec![
            entry(
                entry_flags::END_ON_HIT | entry_flags::END_ON_STAGE,
                60,
                blast_entry,
                vec![
                    BsaItems::Move(ball_moves),
                    BsaItems::Hit(at(0, 60, hit(ball, 0, 1, 50))),
                    BsaItems::Clash(at(
                        0,
                        60,
                        BsaClash {
                            volume: volume(ball, 0),
                            unk30: 0,
                            power: 50,
                            damage: 50,
                            unk36: 0,
                        },
                    )),
                    shows(0),
                ],
            ),
            entry(
                entry_flags::END_ON_STAGE,
                50,
                blast_entry,
                vec![
                    BsaItems::Move(at(0, 0, go(0, 40.0, 0.0))),
                    BsaItems::Hit(at(0, 50, hit(beam, volume_flags::FROM_START, 4, 100))),
                    shows(1),
                ],
            ),
            entry(
                0,
                12,
                -1,
                vec![
                    BsaItems::Move(at(0, 0, go(0, 0.0, 0.0))),
                    BsaItems::Hit(at(1, 6, hit(blast, 0, 1, 0))),
                    shows(2),
                ],
            ),
        ],
    }
}

/// First frame and length of every [`demo_hitbox`].
pub const DEMO_HITBOX_FRAMES: (i16, i16) = (5, 6);

/// The hitbox of demo action `action`: a sphere on the hand, a capsule along
/// the arm or a box in front of the body, in turn.
pub fn demo_hitbox(action: usize) -> BacHitbox {
    let (shape_flags, bone_index, params) = match action % 3 {
        0 => (0, 7, [0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        1 => (1, 9, [0.0, 0.0, 0.0, 0.3, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0]),
        _ => (2, 0, [0.0, 1.0, -0.8, 0.4, 0.3, 0.8, 0.0, 0.4, 0.0, 0.0]),
    };
    BacHitbox {
        hdr: BacItemHeader {
            start_time: DEMO_HITBOX_FRAMES.0,
            duration: DEMO_HITBOX_FRAMES.1,
            unk04: 0,
            cond_flags: 0,
        },
        bdm_entry_id: action as u16,
        hitbox_flags: 0,
        damage_max: 0,
        unk0e: 0,
        unk10: 0,
        shape_flags,
        bdm_bank: 1,
        unk14: 0,
        bone_index,
        params,
    }
}

/// A `_PLAYER.bdm` stand-in: one entry per [`demo_bac`] action, with the
/// damage `action * 10 + version`.
pub fn demo_bdm() -> BdmFile {
    const COUNT: usize = 64;
    let mut b = vec![0u8; 0x10 + COUNT * BDM_ENTRY_SIZE];
    b[0..4].copy_from_slice(b"#BDM");
    b[8..12].copy_from_slice(&(COUNT as u32).to_le_bytes());
    b[12..16].copy_from_slice(&0x10u32.to_le_bytes());
    for id in 0..COUNT {
        let o = 0x10 + id * BDM_ENTRY_SIZE;
        b[o..o + 4].copy_from_slice(&(id as u32).to_le_bytes());
        for k in 0..BDM_SUB_ENTRY_COUNT {
            let damage = (id * 10 + k) as u16;
            let at = o + 4 + k * BDM_SUB_ENTRY_SIZE + 4;
            b[at..at + 2].copy_from_slice(&damage.to_le_bytes());
        }
    }
    BdmFile::parse(&b).expect("synthetic BDM must parse")
}

/// Two fighters close to each other that swing at the same time.
pub fn demo_trade() -> BattleWorld {
    let mut world = BattleWorld::new_training_arena();
    let mut set = demo_bac_set();
    let bdm = set.chara_bdm.as_mut().expect("the demo has hits");
    for sub in bdm.entries.iter_mut().flat_map(|e| &mut e.sub_entries) {
        // The others only do damage.
        sub.damage_type = 3;
        sub.damage_amount = 100;
    }
    let bac = Arc::new(set);
    for (i, f) in world.fighters.iter_mut().enumerate() {
        f.position = Vec3::new(3.0, FIGHTER_HALF_HEIGHT, -4.0 - 1.1 * i as f32);
        f.facing = if i == 0 { Vec3::NEG_Z } else { Vec3::Z };
        f.set_bac(Arc::clone(&bac));
        f.lock_on = Some(1 - i);
        f.enter_skill(20, &Default::default());
    }
    world
}

/// A pelvis with one arm held out in front.
fn demo_rig() -> Rig {
    let bones = [
        ("b_C_Base", None, [0.0, 0.0, 0.0, 1.0]),
        ("b_C_Pelvis", Some(0), [0.0, 0.95, 0.0, 1.0]),
        ("b_R_Shoulder", Some(1), [0.2, 0.45, 0.0, 1.0]),
        ("b_R_Elbow", Some(2), [0.0, 0.0, -0.3, 1.0]),
        ("b_R_Hand", Some(3), [0.0, 0.0, -0.35, 1.0]),
    ];
    Rig::from_esk(&Esk {
        bones: bones
            .into_iter()
            .map(|(name, parent, position)| Bone {
                name: name.to_owned(),
                parent,
                child: None,
                sibling: None,
                relative: BoneTransform {
                    position,
                    ..Default::default()
                },
                inv_bind: None,
            })
            .collect(),
        ..Default::default()
    })
}

/// The clips [`demo_bac`] plays: the arm swings across the front.
fn demo_chara_anims(rig: &Rig) -> AnimBank {
    let shoulder = rig.bone("b_R_Shoulder").expect("the demo rig has an arm");
    // About a radian to each side, as unit quaternions about Y.
    let swing = EanNode {
        rotation: Some(KeyframeTrack {
            frames: vec![0, 16],
            values: vec![
                [0.0, -0.48, 0.0, 0.877_268_5],
                [0.0, 0.48, 0.0, 0.877_268_5],
            ],
        }),
        ..Default::default()
    };
    let clip = ClipMotion {
        frame_count: DEMO_ACTION_LENGTH as u32,
        bones: vec![(shoulder, std::sync::Arc::new(swing))],
        ..Default::default()
    };
    AnimBank {
        clips: vec![Some(clip); 64],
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
        0x00
        | 0x01
        | 0x37
        | 0x3a
        | 0x45
        | 0x48
        | 0x51
        | 0x52
        | 0xc8
        | 0xc9
        | 0xa8
        | 0xa9
        | 0x115..=0x11a => (60, true, [0.0; 3]),
        0x3c..=0x41 => (14, false, [0.0; 3]),
        0x42 | 0x43 => (45, false, [0.0; 3]),
        0x4a..=0x50 => (18, false, [0.0; 3]),
        0x53..=0x5c | 0xc7 | 0xca | 0xcb => (20, false, [0.0; 3]),
        0x5d..=0xa5 | 0xe2..=0xf9 => (18, false, [0.0; 3]),
        // Asleep, and paralysed.
        0xb5 | 0xb6 => (200, true, [0.0; 3]),
        0xb7 => (60, true, [0.0; 3]),
        0xab | 0xad => (16, false, [0.0; 3]),
        0xac | 0xae => (60, true, [0.0; 3]),
        0x109..=0x114 => (24, false, [0.0; 3]),
        _ => (20, false, [0.0; 3]),
    }
}

/// Number of entries in [`demo_cmn_bac`] (covers movement, guard, damage,
/// knockdown, wall-down, stun, float-down and status effect share actions).
const DEMO_CMN_COUNT: usize = 0x130;

/// A `CMN.bac` stand-in for worlds without game data: entries `0..0x120`,
/// each one animation from [`demo_cmn_anims`] with root motion on all axes.
/// The speeds are made up; they only give the share states something to
/// move.
pub fn demo_cmn_bac() -> BacFile {
    let entries = (0..DEMO_CMN_COUNT)
        .map(|i| {
            let (frames, looping, _) = demo_cmn_motion(i as i32);
            let mut types = vec![BacTypeItems::Animation(vec![BacAnimation {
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
            }])];
            // Damage & knockback actions open evasive/vanish cancel windows (`0x800 | 0x1000`).
            if matches!(i, 0x42..=0x49 | 0x5d..=0xa9 | 0x109..=0x11a) {
                types.push(BacTypeItems::BcmCallback(vec![BacBcmCallback {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: if looping { i16::MAX } else { frames as i16 },
                        unk04: 0,
                        cond_flags: 0,
                    },
                    cancel_flags: 0x800 | 0x1000,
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

/// The clips [`demo_cmn_bac`] plays: `b_C_Base` moving at a constant speed.
pub fn demo_cmn_anims() -> AnimBank {
    AnimBank {
        clips: (0..DEMO_CMN_COUNT)
            .map(|i| {
                let (frames, _, per_frame) = demo_cmn_motion(i as i32);
                let last = frames - 1;
                let end = per_frame.map(|v| v * last as f32);
                Some(ClipMotion {
                    frame_count: frames,
                    base: Some(KeyframeTrack {
                        frames: vec![0, last],
                        values: vec![[0.0, 0.0, 0.0, 1.0], [end[0], end[1], end[2], 1.0]],
                    }),
                    ..Default::default()
                })
            })
            .collect(),
    }
}

/// [`demo_bac`] as the character BAC plus [`demo_cmn_bac`], their clips and
/// [`demo_bdm`].
pub fn demo_bac_set() -> BacSet {
    let mut set = BacSet::with_chara(demo_bac());
    set.slots[slot::CMN] = Some(demo_cmn_bac());
    set.cmn_anims = Some(demo_cmn_anims());
    let rig = demo_rig();
    set.chara_anims = Some(demo_chara_anims(&rig));
    set.rig = Some(rig);
    set.chara_bdm = Some(demo_bdm());
    set.set_common_shots(demo_bsa(), Some(demo_bdm()));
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
    with_demo_moves(BattleWorld::new_training_arena(), walled)
}

/// Six fighters in two teams, in a ring of the size of [`demo_brawl`]'s.
pub fn demo_team_brawl() -> BattleWorld {
    use crate::Team::{Alpha, Beta};
    let teams = BattleWorld::new_battle(&[Alpha, Alpha, Alpha, Beta, Beta, Beta]);
    let mut world = with_demo_moves(teams, false);
    world.arena_radius = 2.5;
    world.ceiling = 3.0;
    world
}

fn with_demo_moves(mut world: BattleWorld, walled: bool) -> BattleWorld {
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

/// [`demo_world`] in a ring small enough that the mashing keeps landing hits.
pub fn demo_brawl() -> BattleWorld {
    let mut world = demo_world(false);
    world.arena_radius = 1.5;
    world.ceiling = 3.0;
    world
}
