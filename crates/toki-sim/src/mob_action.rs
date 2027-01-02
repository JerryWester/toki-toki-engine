//! Port of `XG::Game::Battle::MobAction`: the BAC timeline runner.
//!
//! A `MobAction` plays one BAC entry (an "action") at a time: it resolves
//! the action id against the fighter's BAC files, keeps a 16.16 fixed-point
//! frame cursor, and tells the rest of the fighter which timeline items are
//! active this tick (`CheckBacEntryCondition`). `Command` asks it for cancel
//! windows (BAC type 0x07).
//!
//! Differences from the game, all deliberate for now:
//!
//! - **The frame advances by the tick, not the animation.** In the game
//!   `AdvanceFrame` reads the frame back from the body's animation sequencer;
//!   the sim has no animation, so it takes the sequencer-less path
//!   (`frame += dt * 60 * 65536`) as an exact `0x10000` per tick, scaled by
//!   the active BAC time scale (type 0x04).
//! - **Animation length and root motion** come from the EAN banks in
//!   [`BacSet`] (`CMN.ean`, the character's `.ean`), reduced to each clip's
//!   frame count and `b_C_Base` track. Without a bank, an item's own
//!   duration stands in for its length. With no animation item at all, the
//!   action ends at the last item's end. Looping animations are not looped
//!   yet.
//! - **"Main animation layer".** `MobBody::IsMainAnimLayer` is not
//!   decompiled; every animation item counts.
//! - **Only timeline, cancel windows, time scale, hitboxes** (see
//!   [`crate::hit`]) **and the items that move the body** are run (movement
//!   here and in `crate::mob_move`; homing, tracking and ground/air flags in
//!   `crate::mob_move`). Effects, camera, sound and the type 0x0f functions
//!   wait for rendering and the rest of `Mob`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};
use toki_formats::ai::AiRules;
use toki_formats::bac::{
    BacAnimation, BacEntry, BacEyeMovement, BacFile, BacFunction, BacHitbox, BacItemHeader,
    BacProjectile, BacTypeItems, ToonColors, cond_flags,
};
use toki_formats::bdm::BdmFile;
use toki_formats::bsa::BsaFile;
use toki_formats::combination::Combinations;
use toki_formats::ean::{Ean, EanNode, KeyframeTrack};
use toki_formats::esk::BoneTransform;
use toki_formats::event_motions;
use toki_formats::power_up::PowerUps;
use toki_formats::skill::{AwokenNames, SkillAsset, SkillChanges, Transformation};

use crate::camera_motion::CameraBank;
use crate::checksum::{Checksum, StateHasher};
use crate::dual::DualMove;
use crate::hit::BdmBank;
use crate::math;
use crate::pose::{Rig, SLOT_BASE, SLOT_CHEST, SLOT_PELVIS};
use crate::shot::ShotBank;

/// `m_bacSlots28` indices.
///
/// Slot 0 (ids from 0, and `ResolveBacFile`'s fallback) is the character's
/// `_PLAYER.bac`: the BCM's action ids and the share states' ids (the game
/// compares `m_actionIdB8` with 0x0e for a forward step) are its entries.
/// `CMN.bac` is taken to be slot 1 (ids from 1000); its entry 0 is a
/// knocked-down pose, which an unresolved action would otherwise play.
pub mod slot {
    /// The character's `_PLAYER.bac`.
    pub const CHARA: usize = 0;
    /// `CMN.bac`.
    pub const CMN: usize = 1;
    pub const CHARA2: usize = 2;
    /// `CMN_M_QEA.bac`, for the scenes of quests.
    pub const EVENT: usize = 3;
    /// First of the nine equipped skill BACs (5..=13).
    pub const SKILL0: usize = 5;
    pub const KI_BLAST: usize = SKILL0 + 7;
}

/// `header_floats` indices of the character's `_PLAYER.bac` (file `+0x20`,
/// reached through `Mob +0x1218`).
mod header {
    pub const GRAVITY: usize = 0;
    pub const NEUTRAL_UP: usize = 1;
    pub const NEUTRAL_GRAVITY: usize = 2;
    pub const MOVE_UP: usize = 3;
    pub const MOVE_SPEED: usize = 4;
    pub const MOVE_GRAVITY: usize = 5;
    pub const NEAR: usize = 6;
    pub const BLEND_TIME: usize = 9;
    pub const CONTACT: usize = 10;
}

/// The movement parameters a character's BAC header carries. Speeds are per
/// frame, distances in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveParams {
    /// Fallback jump gravity, for jumps without their own.
    pub gravity: f32,
    /// Jump on the spot: lift-off speed and gravity.
    pub neutral_up: f32,
    pub neutral_gravity: f32,
    /// Jump with the stick tilted: lift-off speed, speed along the ground
    /// (stored negative, `-Z` forward) and gravity.
    pub move_up: f32,
    pub move_speed: f32,
    pub move_gravity: f32,
    /// Close range to the lock-on target (`+0x38`).
    pub near: f32,
    /// Default blend time (`Mob +0x12cc`), which is also how long a jump is
    /// held before it turns into a rise.
    pub blend_time: f32,
    /// Range of the BCM's "touching the target" condition (`+0x48`).
    pub contact: f32,
}

/// The exe's close range when a header has none (`0x140f69108`).
const DEFAULT_NEAR: f32 = 4.0;
/// `MobShareStateJump::OnUpdate`'s hold time when the blend time is 0.
const DEFAULT_BLEND_TIME: f32 = 0.2;

/// Number of BAC slots (`m_bacSlots28[15]`).
pub const SLOT_COUNT: usize = 15;

/// `g_14157f988[15]` as `InitBacSlotTable` (0x1400ed6a0) fills it outside
/// the alternate battle mode: action id base per BAC slot. The one of
/// [`slot::EVENT`] is from that mode, which quests use.
pub const SLOT_BASE_IDS: [i32; SLOT_COUNT] = [
    0,
    1000,
    1100,
    event_motions::FIRST_ACTION,
    0,
    1500,
    1600,
    1700,
    1800,
    1900,
    2000,
    2100,
    2200,
    2300,
    2400,
];

/// What the sim keeps of one EAN clip: its length, the `b_C_Base`
/// translation track, which carries the root motion, and the tracks of the
/// bones hitboxes attach to.
#[derive(Debug, Clone, Default)]
pub struct ClipMotion {
    /// `AnimationSequencer::GetAnimationFrameNum`.
    pub frame_count: u32,
    pub base: Option<KeyframeTrack>,
    /// `b_C_Base` itself, for clips that turn the body.
    pub base_node: Option<Arc<EanNode>>,
    /// Tracks by [`Rig`] bone index; empty without a rig.
    pub bones: Vec<(usize, Arc<EanNode>)>,
}

impl ClipMotion {
    /// `b_C_Base`'s translation at `frame`, scaled by the track's `w`.
    fn base_at(&self, frame: f32) -> Vec3 {
        self.base
            .as_ref()
            .and_then(|t| t.sample_vec4(frame))
            .map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]) * v[3])
    }

    /// Where `b_C_Base` takes local +Z at `frame` (x and z).
    fn base_forward_at(&self, frame: f32) -> (f32, f32) {
        let Some(node) = &self.base_node else {
            return (0.0, 1.0);
        };
        // An Euler track wins over a quaternion one (`sampleEanPose`).
        let turned = node
            .euler
            .as_ref()
            .and_then(|t| t.sample_euler_quat(frame, None))
            .or_else(|| node.rotation.as_ref()?.sample_quat(frame));
        let Some([x, y, z, w]) = turned else {
            return (0.0, 1.0);
        };
        (2.0 * (x * z + w * y), 1.0 - 2.0 * (x * x + y * y))
    }
}

/// One EAN bank reduced to [`ClipMotion`]s, indexed by BAC `ean_index`.
/// Static data: sampling it is plain linear interpolation, so it is
/// deterministic across platforms.
#[derive(Debug, Clone, Default)]
pub struct AnimBank {
    pub clips: Vec<Option<ClipMotion>>,
}

impl AnimBank {
    /// `rig` picks the bones whose tracks are kept for posing.
    pub fn from_ean(ean: &Ean, rig: Option<&Rig>) -> Self {
        Self {
            clips: ean
                .clips
                .iter()
                .map(|c| {
                    c.as_ref().map(|c| ClipMotion {
                        frame_count: c.frame_count,
                        base: c.node("b_C_Base").and_then(|n| n.position.clone()),
                        base_node: c.shared_node("b_C_Base"),
                        bones: rig.map_or_else(Vec::new, |rig| {
                            c.nodes
                                .iter()
                                .filter_map(|n| Some((rig.bone(&n.bone_name)?, n.clone())))
                                .collect()
                        }),
                    })
                })
                .collect(),
        }
    }

    pub fn clip(&self, index: i16) -> Option<&ClipMotion> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.clips.get(i))
            .and_then(Option::as_ref)
    }
}

/// BAC animation flags (`BacType00Animation::m_flags`), as XV2-Tools names
/// them: which axes of `b_C_Base` move the character.
pub mod anim_flags {
    pub const MOVE_X: u32 = 0x1;
    pub const MOVE_Y: u32 = 0x2;
    pub const MOVE_Z: u32 = 0x4;
    pub const MOVE_MASK: u32 = MOVE_X | MOVE_Y | MOVE_Z;
    /// Holds the drawn body by its pelvis while the clip blends in, instead
    /// of by `b_C_Base` as every other clip does (flag 0x20, which
    /// `MobAction::vf03` adds to all of them). Such a clip neither moves the
    /// fighter nor pins an axis. See [`super::ClipBlend`].
    pub const HOLD_PELVIS: u32 = 0x10;
    /// Never moves the fighter up or down, not even in the air, and draws
    /// the clip's own height. Most step vanishes have it.
    pub const KEEP_HEIGHT: u32 = 0x40;
    /// `CharaAnimation::PLAY_FLAG_KEEP_FRAME` (`0x200`): continues playing
    /// from the previous animation's current frame instead of restarting at
    /// `frame_start` (used e.g. by stamina-break hit-confirm actions `460->462`
    /// and `461->463`).
    pub const KEEP_FRAME: u32 = 0x200;
    /// Holds the drawn body on the fighter along X, Y or Z: the clip's own
    /// `b_C_Base` travel on that axis is thrown away. Read from the exe
    /// (0x14028b1ac): the model is shifted back by where the bone is.
    pub const HOLD_X: u32 = 0x400;
    pub const HOLD_Y: u32 = 0x800;
    pub const HOLD_Z: u32 = 0x1000;
    /// Blends in even after a clip that turned the body.
    pub const BLEND_TURNED: u32 = 0x4000;

    /// What `CharaAnimation::Play` (CharaAnimation.cpp) leaves of a main
    /// clip's flags.
    pub const fn as_played(flags: u32) -> u32 {
        if flags & HOLD_PELVIS != 0 {
            flags & !(MOVE_MASK | HOLD_X | HOLD_Y | HOLD_Z)
        } else if flags & KEEP_HEIGHT != 0 {
            flags & !(MOVE_Y | HOLD_Y)
        } else {
            flags
        }
    }

    /// The axes (bits 0, 1, 2) on which the pose must not show `b_C_Base`'s
    /// travel: either the fighter itself moves by it, or it is dropped.
    pub const fn pinned_axes(flags: u32) -> u32 {
        let held = (flags & (HOLD_X | HOLD_Y | HOLD_Z)) / HOLD_X;
        (flags & MOVE_MASK) | held
    }
}

/// Type 0x0f functions that are asked for from outside the action.
pub mod functions {
    /// Repeats its part of the action while the button stays down.
    pub const HOLD_LOOP: u16 = 0x00;
    /// Hides the body, as a vanish does.
    pub const HIDE: u16 = 0x06;
    /// Shake the gamepad of the fighter's player.
    pub const VIBRATE_WEAK: u16 = 0x08;
    pub const VIBRATE_MIDDLE: u16 = 0x09;
    pub const VIBRATE_STRONG: u16 = 0x0a;
    /// Attacks do not turn after the fighter.
    pub const UNTRACKED: u16 = 0x17;
    /// The same, but once the button is up the rest of the part is skipped.
    pub const HOLD_LOOP_SKIP: u16 = 0x22;
    /// Lifts loose rocks around the fighter.
    pub const LIFT_ROCKS: u16 = 0x23;
    /// Blows them away.
    pub const BLOW_ROCKS: u16 = 0x24;
    /// The first again, with a chance, a life time and a way to go of its own.
    pub const LIFT_ROCKS_AS: u16 = 0x4b;
    /// Hides the other fighters while the recorded camera runs.
    pub const ALONE: u16 = 0x28;
    /// Splits the picture in a DUAL ultimate.
    pub const SPLIT: u16 = 0x39;
    /// Dodges basic attacks for some stamina.
    pub const DODGE: u16 = 0x43;
    /// The same with little health left.
    pub const DODGE_LOW_HEALTH: u16 = 0x5f;
    /// The same in one kind of form.
    pub const DODGE_IN_FORM: u16 = 0x65;
}

/// How an action splits the picture between the two in a DUAL ultimate
/// (`CameraManager::Divide`, 0x1400b9a90).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureSplit {
    /// How far the line leans to the right, in degrees on a square screen.
    pub angle: f32,
    /// How far each of the two cameras is moved to the right and up.
    pub offsets: [[f32; 2]; 2],
    /// Frames since it began.
    pub elapsed: i32,
}

/// How rocks come loose around a fighter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LooseRocks {
    /// A factor for the game's usual chances.
    pub chance: f32,
    /// In seconds.
    pub life: f32,
    /// Whether they may go while they are in view.
    pub may_vanish: bool,
}

impl Default for LooseRocks {
    fn default() -> Self {
        Self {
            chance: 1.0,
            life: 10.0,
            may_vanish: false,
        }
    }
}

/// Codes of the ki blast skills whose throws `Mob::vf71` lets through.
const CATCHES_DODGERS: [&str; 8] = [
    "_BUL2", "_PSS", "_PSA", "_PSM", "_GGG", "_BCG", "_HAI", "_ESP",
];

/// An equipped skill, apart from its files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillInfo {
    /// The name to show for it.
    pub name: String,
    /// Its short name, such as `GCC` (`SkillSpec::code`).
    pub code: String,
    /// The names of an awoken skill's stages, for the skill palette.
    pub awoken_names: Option<AwokenNames>,
    /// Its hits use the attack and defence values of ki blast supers.
    pub is_ki_blast: bool,
    /// A ki blast that shows an effect while its button is held.
    pub has_hold_effect: bool,
    /// The number in its file names, and what it does (`SkillSpec::kind`).
    pub number: i32,
    /// Its place in the game's list of folders: 0 for supers, 1 for ultimates.
    pub category: i32,
    pub kind: u16,
    /// When the AI uses it, see `SkillSpec`, and how.
    pub ai_side: u16,
    pub ai_ranges: u16,
    pub ai_kind: i16,
    /// The power-up that it gives (`toki_formats::power_up`).
    pub power_up: Option<i32>,
    /// What it turns its user into.
    pub transformation: Option<Transformation>,
    pub script: Option<Arc<AiRules>>,
    /// Its animations were made for this character alone
    /// (`SkillDef::own_ean`).
    pub own_anims: bool,
    /// So were its recorded cameras (`SkillDef::own_camera`).
    pub own_camera: bool,
    /// Its throw catches fighters that dodge basic attacks by themselves.
    pub catches_dodgers: bool,
    /// The attack of two fighters that it is.
    pub dual: Option<DualMove>,
}

/// A fighter's BAC files and the animation banks they play. Static data,
/// shared between snapshots.
#[derive(Debug, Clone)]
pub struct BacSet {
    pub slots: [Option<BacFile>; SLOT_COUNT],
    pub base_ids: [i32; SLOT_COUNT],
    /// `CMN.ean` (BAC EAN type 0).
    pub cmn_anims: Option<AnimBank>,
    /// The character's `.ean` (BAC EAN type 5).
    pub chara_anims: Option<AnimBank>,
    /// `CMN.tal.ean` (BAC EAN type 9), for the lengths of its clips.
    pub tail_anims: Option<AnimBank>,
    /// The animations of the face and of the forehead (types 10 and 11), for
    /// the same.
    pub face_anims: [Option<AnimBank>; 2],
    /// Bones for hitboxes to attach to. Without it they sit at the feet.
    pub rig: Option<Rig>,
    /// `CMN.cam.ean` (camera item kind 3, `Mob +0x598`).
    pub cmn_cameras: Option<CameraBank>,
    /// The character's `.cam.ean` (kind 4, `Mob +0x548`).
    pub chara_cameras: Option<CameraBank>,
    /// The animations (EAN type 2) and cameras (kind 9) of [`slot::EVENT`].
    pub event_anims: Option<AnimBank>,
    pub event_cameras: Option<CameraBank>,
    /// `CMN.bdm` (`Mob +0x4f0`).
    pub cmn_bdm: Option<BdmFile>,
    /// The character's `_PLAYER.bdm` (`Mob +0x4f8`).
    pub chara_bdm: Option<BdmFile>,
    /// The equipped skills' BDMs (`Mob +0x500`), by skill slot.
    pub skill_bdm: [Option<BdmFile>; 9],
    /// The equipped skills' `.ean` files (BAC EAN types 12 to 20), by skill
    /// slot.
    pub skill_anims: [Option<AnimBank>; 9],
    /// The equipped skills' `.cam.ean` files (camera item kind 5).
    pub skill_cameras: [Option<CameraBank>; 9],
    /// What else is known of the equipped skills.
    pub skill_info: [Option<SkillInfo>; 9],
    /// The equipped skills' shots.
    pub skill_shots: [Option<Arc<ShotBank>>; 9],
    /// Everyone's shots, ki blasts mostly (`data/skill/CMN/CMN.bsa`).
    pub common_shots: Option<Arc<ShotBank>>,
    /// Everything that skills can do to their user's stats.
    pub power_ups: Option<Arc<PowerUps>>,
    /// All DUAL ultimates. Set before the skills.
    pub duals: Option<Arc<Combinations>>,
    /// The ids of those that the character knows in this skill set.
    pub known_duals: Vec<i16>,
    /// What replaces this set while the awoken skill has the fighter
    /// transformed. Most have none.
    pub form: Option<Arc<BacSet>>,
    /// [`Self::set_form_skills`] was used for this one.
    pub has_form_skills: bool,
    /// Where the share states' action ids (`MobPlayAction`) resolve. In the
    /// game they are entries of the character's `_PLAYER.bac` (0 idle, 2
    /// run, 7 boost start, ...), so this is that slot's base, 0. The demo
    /// set keeps its movement actions in the CMN slot instead.
    pub share_base: i32,
    /// The id of a created character's race (`char_model_spec.cms`).
    pub created: Option<i32>,
    /// The character's code, such as `GOK`. A few have rules of their own.
    pub chara_code: String,
    /// Its id in `char_model_spec.cms`, if known.
    pub chara_id: Option<u32>,
    /// What the travel of its clips is multiplied with in the Giant Form.
    pub root_scale: [f32; 3],
}

impl Default for BacSet {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            base_ids: SLOT_BASE_IDS,
            cmn_anims: None,
            chara_anims: None,
            tail_anims: None,
            face_anims: [None, None],
            rig: None,
            cmn_cameras: None,
            chara_cameras: None,
            event_anims: None,
            event_cameras: None,
            cmn_bdm: None,
            chara_bdm: None,
            skill_bdm: Default::default(),
            skill_anims: Default::default(),
            skill_cameras: Default::default(),
            skill_info: Default::default(),
            skill_shots: Default::default(),
            common_shots: None,
            power_ups: None,
            duals: None,
            known_duals: Vec::new(),
            form: None,
            has_form_skills: false,
            share_base: SLOT_BASE_IDS[slot::CHARA],
            created: None,
            chara_code: String::new(),
            chara_id: None,
            root_scale: [1.0; 3],
        }
    }
}

impl BacSet {
    pub fn with_chara(bac: BacFile) -> Self {
        let mut set = Self::default();
        set.slots[slot::CHARA] = Some(bac);
        set
    }

    /// Puts a skill's files into skill slot `index` (0 to 8). Its commands go
    /// into [`crate::BcmSet::skills`].
    pub fn set_skill(&mut self, index: usize, skill: &SkillAsset, rig: Option<&Rig>) {
        self.slots[slot::SKILL0 + index] = skill.bac.clone();
        self.skill_bdm[index] = skill.bdm.clone();
        self.skill_anims[index] = skill.ean.as_ref().map(|e| AnimBank::from_ean(e, rig));
        self.skill_cameras[index] = skill.cam_ean.as_ref().map(CameraBank::from_ean);
        let code = &skill.def.spec.code;
        let duals = self.duals.as_ref();
        let dual = duals.and_then(|all| Some(DualMove::new(all.skill(code)?, skill.bcm.as_ref())));
        self.skill_info[index] = Some(SkillInfo {
            dual,
            name: skill.display_name().to_owned(),
            code: skill.def.spec.code.clone(),
            awoken_names: skill.awoken_names.clone(),
            is_ki_blast: skill.is_ki_blast,
            has_hold_effect: skill.has_hold_effect,
            number: i32::from(skill.def.spec.number),
            category: skill.def.kind_index as i32,
            kind: skill.def.spec.kind,
            ai_side: skill.def.spec.ai_side,
            ai_ranges: skill.def.spec.ai_ranges,
            ai_kind: skill.def.spec.ai_kind,
            power_up: skill.def.spec.power_up,
            transformation: skill.def.spec.transformation,
            script: skill.bas.clone().map(Arc::new),
            own_anims: skill.def.own_ean,
            own_camera: skill.def.own_camera,
            catches_dodgers: CATCHES_DODGERS.iter().any(|c| skill.def.name.ends_with(c)),
        });
        self.skill_shots[index] = skill.bsa.as_ref().map(|bsa| {
            Arc::new(ShotBank {
                category: BacProjectile::category_of(skill.def.kind_index),
                number: i32::from(skill.def.spec.number),
                skill_id: i32::from(skill.def.spec.id),
                bsa: bsa.clone(),
                bdm: skill.shot_bdm.clone(),
            })
        });
    }

    /// Adds the character's actions for the time that its awoken skill has it
    /// transformed. They stand in the place of its own file, so everything
    /// else has to be in the set already. `giant` has the bones of the Giant
    /// Form.
    pub fn set_form_actions(&mut self, actions: BacFile, giant: Option<Rig>) {
        let mut form = self.take_form();
        if let Some(rig) = giant {
            form.root_scale = rig.base_scale();
            form.rig = Some(rig);
        }
        form.slots[slot::CHARA] = Some(actions);
        self.form = Some(Arc::new(form));
    }

    /// The skills that change while the awoken skill has the character
    /// transformed. Everything else has to be in the set already.
    pub fn set_form_skills(&mut self, changes: &SkillChanges<SkillAsset>, rig: Option<&Rig>) {
        if changes.is_empty() {
            return;
        }
        let mut form = self.take_form();
        for (index, skill) in changes {
            match skill {
                Some(skill) => form.set_skill(*index, skill, rig),
                None => form.clear_skill(*index),
            }
        }
        form.has_form_skills = true;
        self.form = Some(Arc::new(form));
    }

    /// This set with the skill that `other` has in a slot. In a DUAL ultimate
    /// all play the skill of the one who began it, each with the character's
    /// own animations (`MobCombi::Begin`, 0x140109e20, and `PlayStep`).
    pub(crate) fn with_skill_of(&self, other: &Self, index: usize) -> Self {
        let mut set = self.clone();
        set.slots[slot::SKILL0 + index] = other.slots[slot::SKILL0 + index].clone();
        set.skill_bdm[index] = other.skill_bdm[index].clone();
        set.skill_anims[index] = other.skill_anims[index].clone();
        set.skill_cameras[index] = other.skill_cameras[index].clone();
        set.skill_info[index] = other.skill_info[index].clone();
        set.skill_shots[index] = other.skill_shots[index].clone();
        set
    }

    /// The set of the form so far, or one like this.
    fn take_form(&mut self) -> Self {
        let form = self.form.take();
        form.map_or_else(|| self.clone(), |form| Self::clone(&form))
    }

    fn clear_skill(&mut self, index: usize) {
        self.slots[slot::SKILL0 + index] = None;
        self.skill_bdm[index] = None;
        self.skill_anims[index] = None;
        self.skill_cameras[index] = None;
        self.skill_info[index] = None;
        self.skill_shots[index] = None;
    }

    /// Everyone's shots.
    pub fn set_common_shots(&mut self, bsa: BsaFile, bdm: Option<BdmFile>) {
        self.common_shots = Some(Arc::new(ShotBank {
            category: BacProjectile::COMMON,
            number: 0,
            skill_id: -1,
            bsa,
            bdm,
        }));
    }

    /// The file that `item`'s shot is in. A few skills shoot those of another
    /// skill, which is not loaded.
    pub fn shot_bank(&self, item: &BacProjectile) -> Option<&Arc<ShotBank>> {
        self.skill_shots
            .iter()
            .chain([&self.common_shots])
            .flatten()
            .find(|b| b.has(item))
    }

    /// `ResolveBacFile` (0x1400ee540) without its fallback: the slot and
    /// local index that hold `action_id`, searching the highest slot first.
    pub fn resolve(&self, action_id: i32) -> Option<(usize, usize)> {
        let lookup = |i: usize, base: i32| {
            let bac = self.slots[i].as_ref()?;
            let local = usize::try_from(action_id - base).ok()?;
            (!bac.entries.get(local)?.is_empty()).then_some((i, local))
        };
        (0..SLOT_COUNT)
            .rev()
            .find_map(|i| lookup(i, self.base_ids[i]))
            // Ids the character's file leaves empty come from `CMN.bac` under
            // the same number: the step-vanish follow-ups (700..717) that
            // every BCM names exist only there. In the game `CMN.bac` is in
            // slot 0 and the character's file in slot 4, both with base 0
            // (`Mob::SetCharacterFiles`), which does exactly this.
            .or_else(|| lookup(slot::CMN, 0))
    }

    /// The character's movement parameters, from its BAC header.
    pub fn params(&self) -> MoveParams {
        let h = self.slots[slot::CHARA]
            .as_ref()
            .map_or([0.0; 12], |b| b.header_floats);
        let or = |v: f32, default: f32| if v > 0.0 { v } else { default };
        MoveParams {
            gravity: h[header::GRAVITY],
            neutral_up: h[header::NEUTRAL_UP],
            neutral_gravity: h[header::NEUTRAL_GRAVITY],
            move_up: h[header::MOVE_UP],
            move_speed: h[header::MOVE_SPEED],
            move_gravity: h[header::MOVE_GRAVITY],
            near: or(h[header::NEAR], DEFAULT_NEAR),
            blend_time: or(h[header::BLEND_TIME], DEFAULT_BLEND_TIME),
            contact: h[header::CONTACT],
        }
    }

    fn entry(&self, at: (usize, usize)) -> Option<&BacEntry> {
        self.slots[at.0].as_ref()?.entries.get(at.1)
    }

    /// The animations of a layer of [`LAYER_BANKS`].
    fn layer_anims(&self, index: usize) -> Option<&AnimBank> {
        match index {
            TAIL => self.tail_anims.as_ref(),
            _ => self.face_anims[index - 1].as_ref(),
        }
    }

    /// `ResolveEanBank` for the banks the sim loads: type 0 is `CMN.ean`, type
    /// 2 is for the scenes of quests,
    /// type 5 the character's, and 12 to 20 are the skills'. Tails and faces
    /// have [`Self::layer_anims`]. [`own_bank`] makes type -2 one of these.
    pub fn anim_bank(&self, ean_type: i16) -> Option<&AnimBank> {
        match ean_type {
            0 => self.cmn_anims.as_ref(),
            event_motions::POSES_TYPE => self.event_anims.as_ref(),
            5 => self.chara_anims.as_ref(),
            _ => {
                let index = skill_bank_slot(ean_type)?;
                self.skill_anims[index].as_ref()
            }
        }
    }

    /// `Mob::GetSequencer` (0x1400c8460) for the banks that are loaded; that
    /// of kind 16 is not. Kind 5 is the camera of the skill in use.
    pub fn camera_bank(&self, kind: u16, skill_slot: i32) -> Option<&CameraBank> {
        match kind {
            3 => self.cmn_cameras.as_ref(),
            4 => self.chara_cameras.as_ref(),
            event_motions::CAMERA_KIND => self.event_cameras.as_ref(),
            5 => self
                .skill_cameras
                .get(usize::try_from(skill_slot).ok()?)?
                .as_ref(),
            _ => None,
        }
    }

    /// `Hit::ResolveBdmFile` (0x140148f30). A shot has its own file, see
    /// [`crate::BattleWorld::hit_entry`].
    pub fn bdm(&self, bank: BdmBank, skill_slot: i32) -> Option<&BdmFile> {
        match bank {
            BdmBank::Cmn => self.cmn_bdm.as_ref(),
            BdmBank::Chara => self.chara_bdm.as_ref(),
            BdmBank::Skill => self
                .skill_bdm
                .get(usize::try_from(skill_slot).ok()?)?
                .as_ref(),
            BdmBank::Shot => None,
        }
    }

    fn clip_of(&self, anim: &BacAnimation, skill_slot: i32) -> Option<&ClipMotion> {
        self.anim_bank(own_bank(anim.ean_type, skill_slot))?
            .clip(anim.ean_index)
    }
}

/// EAN type of the first skill slot's bank.
const SKILL_BANK0: i16 = 12;

/// The skill slot whose animations an EAN type (12 to 20) means.
pub fn skill_bank_slot(ean_type: i16) -> Option<usize> {
    let index = usize::try_from(ean_type.checked_sub(SKILL_BANK0)?).ok()?;
    (index < 9).then_some(index)
}

/// `Chara::vf106`: whether the clips of an EAN type were made for a body of
/// the usual size and are played by all.
pub(crate) fn is_shared_bank(ean_type: i16) -> bool {
    matches!(ean_type, 0..=3 | 12..=20 | 40..=43 | 66..=94 | 96..=98)
}

/// Type -2 means the bank of the skill in use.
fn own_bank(ean_type: i16, skill_slot: i32) -> i16 {
    if ean_type == -2 && skill_slot >= 0 {
        SKILL_BANK0 + skill_slot as i16
    } else {
        ean_type
    }
}

/// `BacTriggerState`: what `CheckBacEntryCondition` reports for one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Outside the item's window (`-1`).
    Inactive,
    /// The window started this tick (`0`).
    Enter,
    /// Inside the window (`1`).
    Stay,
    /// The window ended this tick (`2`).
    Exit,
    /// Started and ended within one tick (`3`).
    EnterAndExit,
}

impl Trigger {
    pub fn is_active(self) -> bool {
        self != Trigger::Inactive
    }
}

/// Whether an item is for such a character.
fn is_for(hdr: &BacItemHeader, is_created: bool) -> bool {
    let other = match is_created {
        true => cond_flags::SELF_FLAG_B0_CLEAR,
        false => cond_flags::SELF_FLAG_B0_SET,
    };
    hdr.cond_flags & other == 0
}

/// `sub_1400bdc10`: where `[prev, cur]` (16.16 frames, `prev == -1` on an
/// action's first tick) falls against the item's `[start, start + duration)`
/// window. A window that reaches the action's end (`end`) never reports an
/// exit. All comparisons are unsigned, as in the game.
///
/// Some items are only for created characters or only for everyone else
/// (`CheckBacEntryCondition`, 0x1400ee660).
pub fn item_trigger(
    prev: i32,
    cur: i32,
    hdr: &BacItemHeader,
    end: i32,
    is_created: bool,
) -> Trigger {
    if !is_for(hdr, is_created) {
        return Trigger::Inactive;
    }
    let dur = hdr.duration as u16 as u32;
    if dur == 0 {
        return Trigger::Inactive;
    }
    let (prev, cur, end) = (prev as u32, cur as u32, end as u32);
    let start = (hdr.start_time as u16 as u32) << 16;
    if start > cur {
        return Trigger::Inactive;
    }
    let stop = start.wrapping_add(dur << 16);
    let first = prev == u32::MAX;
    if !first && prev >= stop {
        return Trigger::Inactive;
    }
    let entered = first || prev < start;
    if cur < stop || end <= stop {
        if entered {
            Trigger::Enter
        } else {
            Trigger::Stay
        }
    } else if entered {
        Trigger::EnterAndExit
    } else {
        Trigger::Exit
    }
}

/// `CancelRange` lists (`m_cancelWindows180[20]`), indexed like
/// `GetCancelWindowList` (bits 5 and 6 have no list).
const CANCEL_BITS: [u32; 20] = [
    1 << 0,
    1 << 1,
    1 << 2,
    1 << 3,
    1 << 4,
    1 << 7,
    1 << 8,
    1 << 9,
    1 << 10,
    1 << 11,
    1 << 12,
    1 << 13,
    1 << 14,
    1 << 15,
    1 << 16,
    1 << 17,
    1 << 18,
    1 << 19,
    1 << 20,
    1 << 21,
];

/// `GetCancelWindowList` (0x1400f4c90): the lowest listed bit picks the
/// list; a mask with none of them falls back to list 0.
fn cancel_list_index(mask: u32) -> usize {
    CANCEL_BITS.iter().position(|b| mask & b != 0).unwrap_or(0)
}

/// Port of `MobAction` (0x3f0 bytes, `Mob +0x11d0`).
#[derive(Debug, Clone)]
pub struct MobAction {
    bac: Arc<BacSet>,
    /// Borrowed `BacSet` while playing another fighter's throw-victim actions
    /// (`MobAction::m_borrowedSet0a0` during `LockSkillDamage`).
    borrowed_bac: Option<Arc<BacSet>>,
    /// The files from the next action on, if they are others.
    next_bac: Option<Arc<BacSet>>,
    action_id: i32,           // m_actionIdB8
    prev_action_id: i32,      // m_prevActionIdBC
    entry: Option<(u8, u16)>, // m_curBacFileB0 / m_curBacEntryC0
    action_change_count: i32, // m_actionChangeCountC8
    prev_frame: i32,          // m_prevFrameCC
    frame: i32,               // m_frameD0
    /// See [`Self::command_frame`].
    command_frame: i32,
    first_anim: Option<u16>,               // m_firstAnimE0
    last_anim: Option<u16>,                // m_lastAnimE8
    fallback_frame: i32,                   // m_fallbackFrameF0
    end_frame: i32,                        // m_endFrameF4
    cancel_windows: [Vec<(i32, i32)>; 20], // m_cancelWindows180
    active_skill_slot: i32,                // m_activeSkillSlot364
    /// How the chest is turned to what the fighter aims at, on top of the clip
    /// (`Chara::LookWithBody`). Set when all have moved, gone in the next tick.
    pub(crate) chest_bend: Quat,
    /// `MobSetAnimSpeed`: the animation sequencer's speed, which the frame
    /// follows. The boost dash raises it toward its target.
    anim_speed: f32,
    /// Temporary rate override remaining in 16.16 fixed frames (`Mob +0x2728`,
    /// e.g. Just Guard `0.25x` slowdown for 30 frames).
    rate_override_frames: i32,
    /// Speed to restore when `rate_override_frames` expires (`Mob +0x272c`).
    rate_after: f32,
    /// Hitbox items that have hit someone (`m_hitboxHitCounts368`).
    hitbox_has_hit: BTreeSet<u16>,
    /// Whether each hitbox counts only once (`Mob +0x5c & 0x2000`).
    spends_hitboxes: bool,
    hitbox_ids: BTreeMap<u16, u32>,   // m_hitboxIdMap388
    lock_targets: BTreeMap<u16, i16>, // m_lockTargetMap3e0
    /// Counts [`Self::start_action`], for the camera to notice a new one.
    starts: u32,
    /// Loop replay tracking (`m_replayCount100` / `m_replayStart104` /
    /// `m_replayFrame108`): keeps `BacMovement` acceleration continuous across
    /// looping animation clips (e.g. throw arcs in `GOK`/`VGT` `BAC[603]`).
    replay_count: i32,
    replay_start: i32,
    replay_end: i32,
    charge: Charge,
    /// The action's [`Self::hold_loop`] goes on (`m_unk10c`).
    hold_loop_on: bool,
    /// What the next step adds, after [`Self::end_hold_loop`] (16.16).
    skipped: i32,
    blend: ClipBlend,
    pelvis: PelvisHeight,
    /// Of the banks [`LAYER_BANKS`].
    layers: [SideLayer; 3],
    gaze: Option<Gaze>,
    /// The fighter is in the air (`Mob +0x54 & 0x30`), as
    /// [`Self::set_in_air`] last said.
    in_air: bool,
}

/// `Mob +0x9f0` and `+0x9f8`: an attack held back while its button stays down.
/// Set up by a type 0x06 item (`vf11`, 0x1400f8930) or a type 0x19 item (`vf35`,
/// 0x1400f8820); no action has both. All times are 16.16.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Charge {
    /// The frames the action crosses while charging.
    start: i32,
    end: i32,
    /// How long a full charge takes.
    ticks: i32,
    /// Item mode 1: the action keeps its speed.
    full_speed: bool,
    /// Type 0x19: goes on with another command (`MobCancelCharge`).
    to_command: bool,
    active: bool,
    elapsed: i32,
}

/// How the playing animation item takes over from the one before it
/// (`CharaAnimation +0x7c`), and how the body is held meanwhile.
///
/// While a clip blends in, the game draws the body with `b_C_Base` on the
/// fighter, wherever the clip has it (`Chara::CalcRootOffset`, 0x14028b040).
/// Once the blend is over that shift stays as it is, and from then on the
/// clip's own travel shows. So a clip whose root starts away from the origin,
/// like Goku's flight around a target (0.65 m down), is not drawn there.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct ClipBlend {
    /// The animation item, by its index in the entry.
    item: Option<u16>,
    /// The clip's share in the pose, 1 once it has taken over, and how much
    /// it gains per frame.
    weight: f32,
    rate: f32,
    /// Still blending in: [`Self::shift`] follows the clip's root.
    holding: bool,
    shift: Vec3,
    /// The fighter was in the air when the clip started.
    in_air: bool,
}

/// How high the shared clips have the pelvis, for [`Fighter::raise`]; 0 in
/// clips that were made for the character. It outlasts the action, because the
/// next one blends in from there.
///
/// [`Fighter::raise`]: crate::Fighter::raise
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct PelvisHeight {
    shown: f32,
    /// Where the playing clip started to blend in.
    from: f32,
}

/// EAN types with a layer of their own: the tail (`CMN.tal.ean`), the face and
/// the forehead (`.fce.ean`).
const LAYER_BANKS: [i16; 3] = [9, 10, 11];
/// Which of them is the tail.
const TAIL: usize = 0;
/// EAN type of the character's own animations. They move the tail themselves.
const CHARA_BANK: i16 = 5;
/// BAC flags of a layer's animation item: it stops the layer instead.
const STOP_LAYER: u32 = 0x10000;
/// The layer also lies over skill animations made for the character alone.
/// Those move the face themselves, so any other layer gives way to them
/// (0x140285899 in `Chara::vf02`).
const OVER_OWN: u32 = 0x2000;

/// The animation on a layer beside the body's (`CharaAnimation` 9 to 11 of
/// `Chara`). It has its own clock: it goes on while the action loops or (a
/// guess) is slowed down by a time scale, and holds its last frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SideLayer {
    playing: bool,
    clip: i16,
    frame: f32,
    /// Where the clip ends, and where it then goes on from if it loops.
    end: f32,
    loop_start: Option<f32>,
    speed: f32,
    /// See [`ClipBlend`]. The rest is where the bones were before.
    weight: f32,
    rate: f32,
    flags: u32,
    /// The clip and frame that were last seen.
    shown: Option<(i16, f32)>,
    /// What the bones come from while the clip blends in, or the body's clip
    /// does. `None` leaves that to the body's clip.
    from: Option<(i16, f32)>,
}

impl Default for SideLayer {
    /// What `Mob::PlayAction` (0x1400c3be0) starts with every action: clip 0,
    /// at once.
    fn default() -> Self {
        Self {
            playing: true,
            clip: 0,
            frame: 0.0,
            end: f32::MAX,
            loop_start: None,
            speed: 1.0,
            weight: 1.0,
            rate: 1.0,
            flags: 0,
            shown: None,
            from: None,
        }
    }
}

impl SideLayer {
    /// `CharaAnimation::Update` (0x14028ba70).
    fn advance(&mut self, frames: f32) {
        self.frame += frames * self.speed;
        if self.frame >= self.end {
            let span = self.end - self.loop_start.unwrap_or(self.end);
            if span > 0.0 {
                let laps = ((self.frame - self.end) / span).floor() + 1.0;
                self.frame -= laps * span;
            } else {
                self.frame = self.end;
            }
        }
        self.weight = (self.weight + self.rate * frames).min(1.0);
    }

    /// Where a face goes when its item ends (`MobAction::vf04`): back to clip
    /// 0, by a fifth per frame.
    fn relax(self) -> Self {
        let ClipBlend { weight, rate, .. } = ClipBlend::new(0.0, 0.2);
        Self {
            weight,
            rate,
            shown: self.shown,
            from: self.shown,
            ..Self::default()
        }
    }
}

impl Checksum for SideLayer {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            playing,
            clip,
            frame,
            end,
            loop_start,
            speed,
            weight,
            rate,
            flags,
            shown,
            from,
        } = self;
        playing.checksum(h);
        clip.checksum(h);
        for v in [frame, end, speed, weight, rate] {
            v.checksum(h);
        }
        flags.checksum(h);
        loop_start.checksum(h);
        for at in [shown, from] {
            at.map(|(clip, _)| clip).checksum(h);
            at.map(|(_, frame)| frame).checksum(h);
        }
    }
}

/// How a tail or a face is drawn over the body's clip, for the renderer. Clips
/// are those of its own bank, each with a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerPose {
    pub clip: (i16, f32),
    /// The clip's share, from 0 to 1.
    pub weight: f32,
    /// Where the bones were before. A tail is taken to have been there before
    /// the body's clip, while that still blends in, and a face before its own.
    /// `None`: where the body's clips have them.
    pub from: Option<(i16, f32)>,
}

/// Where the eyes look (`Common::CharaGaze`), by BAC type 0x15.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gaze {
    /// Directions of [`GAZE_U`], and how far the eyes turn there.
    from: (u16, f32),
    to: (u16, f32),
    /// Frames that the turn takes, frames until it is over, and those since
    /// the start.
    turn: f32,
    hold: f32,
    elapsed: f32,
}

/// How far the pictures of the left and the right pupil move for each of nine
/// directions: right, ahead and left in the picture, for up, level and down
/// (`CharaGaze.cpp`).
const GAZE_U: [[f32; 2]; 3] = [[-0.15, -0.04], [0.0, 0.0], [0.04, 0.15]];
const GAZE_V: [[f32; 2]; 9] = [
    [-0.03, -0.0015],
    [-0.025, -0.025],
    [-0.0015, -0.03],
    [0.0, 0.0],
    [0.0, 0.0],
    [0.0, 0.0],
    [0.07, 0.08],
    [0.07, 0.07],
    [0.08, 0.07],
];

impl Gaze {
    fn new(item: &BacEyeMovement) -> Self {
        Self {
            from: (item.arg0c, item.arg18),
            to: (item.arg0e, item.arg1c),
            turn: item.arg10 as f32,
            hold: item.arg14 as f32,
            elapsed: 0.0,
        }
    }

    /// `ApplyGaze` (0x1402a1fe0), without the size of the eyes.
    fn offsets(&self) -> Option<[[f32; 2]; 2]> {
        let at = |(direction, far): (u16, f32), eye: usize| {
            let v = GAZE_V.get(usize::from(direction))?[eye];
            let u = GAZE_U[usize::from(direction % 3)][eye];
            Some(Vec2::new(u, v) * far)
        };
        let share = if self.turn > 0.0 {
            (self.elapsed / self.turn).min(1.0)
        } else {
            1.0
        };
        let eye = |eye| {
            Some(
                at(self.from, eye)?
                    .lerp(at(self.to, eye)?, share)
                    .to_array(),
            )
        };
        Some([eye(0)?, eye(1)?])
    }
}

/// See [`MobAction::charge_window`]; frames are 16.16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChargeWindow {
    pub start: i32,
    pub end: i32,
    pub stops_at_end: bool,
    /// Ends in another command, not in another action of the same one.
    pub to_command: bool,
}

/// One movement item's share of this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovementStep {
    pub flags: u32,
    /// The item's velocity now, per frame.
    pub vel: Vec3,
    pub accel: Vec3,
    /// How many action frames of the item this tick covers.
    pub frames: f32,
    pub trigger: Trigger,
}

impl ClipBlend {
    /// `ComputeMotionBlendParams` (0x1400bdc80): the first frame counts at
    /// once, and a rate of 1 needs no blend at all.
    fn new(weight: f32, rate: f32) -> Self {
        let (weight, rate) = if rate >= 1.0 {
            (1.0, 1.0)
        } else {
            (weight + rate, rate)
        };
        Self {
            weight,
            rate,
            ..Self::default()
        }
    }
}

impl MovementStep {
    /// The distance covered, in the item's own space.
    pub fn offset(&self) -> Vec3 {
        self.vel * self.frames + self.accel * (0.5 * self.frames * self.frames)
    }
}

impl MobAction {
    pub fn new(bac: Arc<BacSet>) -> Self {
        Self {
            bac,
            borrowed_bac: None,
            next_bac: None,
            action_id: -1,
            prev_action_id: -1,
            entry: None,
            action_change_count: 0,
            prev_frame: -1,
            command_frame: -1,
            frame: -1,
            first_anim: None,
            last_anim: None,
            fallback_frame: 0,
            end_frame: 0,
            cancel_windows: Default::default(),
            active_skill_slot: -1,
            chest_bend: Quat::IDENTITY,
            anim_speed: 1.0,
            rate_override_frames: 0,
            rate_after: 1.0,
            hitbox_has_hit: BTreeSet::new(),
            spends_hitboxes: false,
            hitbox_ids: BTreeMap::new(),
            lock_targets: BTreeMap::new(),
            starts: 0,
            replay_count: 0,
            replay_start: 0,
            replay_end: 0,
            charge: Charge::default(),
            hold_loop_on: false,
            skipped: 0,
            blend: ClipBlend::default(),
            pelvis: PelvisHeight::default(),
            layers: Default::default(),
            gaze: None,
            in_air: false,
        }
    }

    /// `MobSetAnimSpeed`; an action starts at 1.
    pub fn set_anim_speed(&mut self, speed: f32) {
        self.anim_speed = speed;
    }

    pub fn anim_speed(&self) -> f32 {
        self.anim_speed
    }

    /// Temporarily overrides action playback speed (`Mob::Func0D9390` Just
    /// Guard slowdown: `0.25x` for 30 frames).
    pub fn set_rate_override(&mut self, rate: f32, frames: f32) {
        let fixed = (frames * 65536.0) as i32;
        if fixed <= 0 {
            return;
        }
        if self.rate_override_frames <= 0 {
            self.rate_after = self.anim_speed;
        }
        self.anim_speed = rate.max(0.0);
        self.rate_override_frames = fixed;
    }

    /// How many times an `ActionTiming` item has played its frames again.
    pub fn replay_count(&self) -> i32 {
        self.replay_count
    }

    pub fn has_rate_override(&self) -> bool {
        self.rate_override_frames > 0
    }

    /// Active BAC Type `0x03` invulnerability / super-armor type this tick
    /// (`Mob::vf77`), if any.
    ///
    /// Key values from `Mob.cpp`:
    /// - `0`: full invulnerability (ignores hits)
    /// - `2`, `0x14`: super armor (takes damage, resists hitstun)
    /// - `3`, `0x13`: unbreakable armor (no victim Ki gain)
    /// - `5`, `0x15`: stamina-draining super armor (breaks if stamina hits 0)
    pub fn active_invulnerability(&self) -> Option<i16> {
        let e = self.entry()?;
        for item in e.invulnerabilities() {
            if matches!(self.trigger(&item.hdr), Trigger::Enter | Trigger::Stay) {
                return Some(item.invuln_type);
            }
        }
        None
    }

    /// The fighter's files, in which its next action is looked up.
    pub fn bac(&self) -> &Arc<BacSet> {
        self.next_bac.as_ref().unwrap_or(&self.bac)
    }

    /// Whether the fighter's current action is from the files of a form that
    /// has other skills, so that their slots mean those.
    pub fn has_form_skills(&self) -> bool {
        self.bac.has_form_skills
    }

    /// Other files for the actions to come. The current one goes on in its
    /// own file, as in the game.
    pub(crate) fn swap_bac(&mut self, bac: Arc<BacSet>) {
        self.next_bac = Some(bac);
    }

    /// The files of another character, at once (0x1400e7a00). The action goes
    /// on where it is, in the new file. Returns false if that lacks it.
    pub(crate) fn swap_character(&mut self, bac: Arc<BacSet>) -> bool {
        self.bac = bac;
        self.next_bac = None;
        if self.is_borrowing_bac() || !self.is_active() {
            return true;
        }
        let Some((s, i)) = self.bac.resolve(self.action_id) else {
            return false;
        };
        self.entry = Some((s as u8, i as u16));
        let anims = self.entry().map_or(&[][..], |e| e.animations());
        let first = anims.iter().position(is_main_layer).map(|i| i as u16);
        let last = anims.iter().rposition(is_main_layer).map(|i| i as u16);
        self.first_anim = first;
        self.last_anim = last;
        self.end_frame = self.compute_end_frame();
        self.build_cancel_windows();
        true
    }

    /// Where an action that starts now is looked up.
    fn next_active_bac(&self) -> &Arc<BacSet> {
        self.borrowed_bac.as_ref().unwrap_or(self.bac())
    }

    /// The `BacSet` currently resolving actions and animation clips: the
    /// borrowed attacker set during `LockSkillDamage`, or this fighter's own.
    pub fn active_bac(&self) -> &Arc<BacSet> {
        self.borrowed_bac.as_ref().unwrap_or(&self.bac)
    }

    /// Sets or clears a borrowed `BacSet` (`MobAction::m_borrowedSet0a0`). The
    /// action so far is over, because its number means another one there.
    pub(crate) fn set_borrowed_bac(&mut self, bac: Option<Arc<BacSet>>) {
        self.borrowed_bac = bac;
        self.prev_frame = -1;
    }

    pub fn is_borrowing_bac(&self) -> bool {
        self.borrowed_bac.is_some()
    }

    /// `MobAction::GetCurrentBacBaseId`: base action id of the slot holding
    /// the currently playing entry.
    pub fn current_bac_base_id(&self) -> i32 {
        self.entry
            .map_or(0, |(s, _)| self.active_bac().base_ids[s as usize])
    }

    /// `MobAction::GetCurrentBacSlotIndex`.
    pub(crate) fn current_bac_slot(&self) -> Option<usize> {
        self.entry.map(|(s, _)| s as usize)
    }

    /// Replaces the BAC files and stops the current action.
    pub fn set_bac(&mut self, bac: Arc<BacSet>) {
        *self = Self {
            action_change_count: self.action_change_count,
            starts: self.starts,
            ..Self::new(bac)
        };
    }

    /// The action being played, if any.
    pub fn is_active(&self) -> bool {
        self.entry.is_some()
    }

    pub fn action_id(&self) -> i32 {
        if self.is_active() { self.action_id } else { -1 }
    }

    /// Counts the actions that have started, to tell a new one from the last
    /// even if it is the same.
    pub fn starts(&self) -> u32 {
        self.starts
    }

    pub fn prev_action_id(&self) -> i32 {
        self.prev_action_id
    }

    /// `m_frameD0`, or the fallback before the first advance (16.16).
    pub fn frame(&self) -> i32 {
        if self.frame == -1 {
            self.fallback_frame
        } else {
            self.frame
        }
    }

    /// The frame that this tick's commands go by (16.16). The game looks for
    /// commands (`Command::vf31`) before `Mob::vf38` moves the action on, so
    /// that is still the last tick's frame, whose hits have landed by then.
    /// So a cancel window that opens with a hit never costs that hit. Between
    /// two ticks it is [`Self::frame`].
    pub fn command_frame(&self) -> i32 {
        if self.command_frame == -1 {
            self.fallback_frame
        } else {
            self.command_frame
        }
    }

    /// The commands of this tick are done.
    pub(crate) fn end_commands(&mut self) {
        self.command_frame = self.frame;
    }

    /// `m_frameD0` as stored: `-1` until the first advance.
    pub fn raw_frame(&self) -> i32 {
        self.frame
    }

    pub fn prev_frame(&self) -> i32 {
        self.prev_frame
    }

    /// `vf02` (0x1400f4ad0): the action's end frame (16.16).
    pub fn end_frame(&self) -> i32 {
        self.end_frame
    }

    pub fn active_skill_slot(&self) -> i32 {
        self.active_skill_slot
    }

    /// The BAC entry being played.
    pub fn entry(&self) -> Option<&BacEntry> {
        let (s, i) = self.entry?;
        self.active_bac().entry((s as usize, i as usize))
    }

    /// [`Self::entry`] in a set the caller holds, so that the fighter can
    /// change while its items run.
    pub(crate) fn entry_in<'a>(&self, bac: &'a BacSet) -> Option<&'a BacEntry> {
        let (s, i) = self.entry?;
        bac.entry((s as usize, i as usize))
    }

    /// Stops the action (`Reset` without a new one).
    pub fn stop(&mut self) {
        self.prev_action_id = self.action_id;
        self.reset();
    }

    /// `Reset` (0x1400f5c00), the parts the sim keeps.
    fn reset(&mut self) {
        self.action_id = -1;
        self.entry = None;
        self.prev_frame = -1;
        self.frame = -1;
        self.command_frame = -1;
        self.first_anim = None;
        self.last_anim = None;
        self.fallback_frame = 0;
        self.end_frame = 0;
        for w in &mut self.cancel_windows {
            w.clear();
        }
        self.active_skill_slot = -1;
        self.anim_speed = 1.0;
        self.rate_override_frames = 0;
        self.rate_after = 1.0;
        self.hitbox_has_hit.clear();
        self.spends_hitboxes = false;
        self.hitbox_ids.clear();
        self.lock_targets.clear();
        self.replay_count = 0;
        self.replay_start = 0;
        self.replay_end = 0;
        self.charge = Charge::default();
        self.hold_loop_on = false;
        self.skipped = 0;
        self.blend = ClipBlend::default();
    }

    /// `StartAction` (0x1400f3da0). Returns `false` if no BAC holds the id
    /// (the game falls back to `CMN.bac` entry 0; with no `CMN.bac` loaded
    /// the sim stops instead).
    pub fn start_action(&mut self, action_id: i32) -> bool {
        let prev = self.action_id;
        let kept_anim_frame = self
            .is_active()
            .then(|| {
                let cur = self.frame();
                let (i, a) = self.anim_at(cur)?;
                Some(self.local_anim_frame(i, a, cur))
            })
            .flatten();
        if let Some(bac) = self.next_bac.take() {
            self.bac = bac;
        }
        self.reset();
        self.starts = self.starts.wrapping_add(1);
        self.prev_action_id = prev;
        self.action_id = action_id;
        // The game bumps `m_actionChangeCountC8` only for some skill changes
        // (`sub_1400f5790`, not decompiled); the count is kept but unused.

        let active = self.active_bac();
        let found = active.resolve(action_id).or_else(|| {
            let first = active.slots[0].as_ref()?;
            (!first.entries.is_empty()).then_some((0, 0))
        });
        let Some((s, i)) = found else {
            self.action_id = -1;
            return false;
        };
        self.entry = Some((s as u8, i as u16));
        if (slot::SKILL0..slot::SKILL0 + 9).contains(&s) {
            self.active_skill_slot = (s - slot::SKILL0) as i32;
        }

        let anims = self.entry().map_or(&[][..], |e| e.animations());
        let first = anims.iter().position(is_main_layer).map(|i| i as u16);
        let last = anims.iter().rposition(is_main_layer).map(|i| i as u16);
        let first_anim = first.and_then(|i| anims.get(i as usize)).copied();
        self.first_anim = first;
        self.last_anim = last;

        self.end_frame = self.compute_end_frame();
        if let (Some(anim), Some(local_f)) = (first_anim, kept_anim_frame)
            && anim.flags & anim_flags::KEEP_FRAME != 0
        {
            let start_time = (anim.hdr.start_time as u16 as i32) << 16;
            let kept = (start_time + (local_f.max(0.0) * 65536.0) as i32).min(self.end_frame);
            self.frame = kept;
            self.fallback_frame = kept;
            if kept > 0 {
                self.prev_frame = kept - 1;
            }
        } else {
            let start = self.start_frame();
            self.frame = start;
            self.fallback_frame = start;
        }
        self.build_cancel_windows();
        self.hold_loop_on = self.hold_loop().is_some();
        // The item that starts at once is put on right away.
        self.update_blend(0.0);
        self.layers = self.layers.map(|layer| SideLayer {
            shown: layer.shown,
            ..SideLayer::default()
        });
        self.update_layers(None);
        self.gaze = None;
        self.update_gaze(None);
        true
    }

    /// `vf01` (0x1400f4ba0): the first animation's start frame.
    fn start_frame(&self) -> i32 {
        let Some(e) = self.entry() else { return 0 };
        self.first_anim
            .and_then(|i| e.animations().get(i as usize))
            .map_or(0, |a| (a.frame_start as i32) << 16)
    }

    /// `vf02` (0x1400f4ad0). See the module docs for the stand-ins.
    fn compute_end_frame(&self) -> i32 {
        let Some(e) = self.entry() else { return 0 };
        let anims = e.animations();
        let (Some(first), Some(last)) = (self.first_anim, self.last_anim) else {
            let end = e.types.iter().map(max_item_end).max().unwrap_or(0);
            return end << 16;
        };
        let last_anim = &anims[last as usize];
        let end = if last_anim.frame_end < 0 {
            match self.active_bac().clip_of(last_anim, self.active_skill_slot) {
                Some(clip) => clip.frame_count as i32 - 1,
                // No EAN loaded: the item's duration stands in.
                None => {
                    last_anim.frame_start as i32 + (last_anim.hdr.duration as u16 as i32).max(1) - 1
                }
            }
        } else {
            last_anim.frame_end as i32
        };
        let mut total = last_anim.hdr.start_time as u16 as i32 + end;
        if last != first {
            total -= last_anim.frame_start as u16 as i32;
        }
        (total as i16 as i32) << 16
    }

    /// `vf12` (0x1400f8130): cancel windows from the type 0x07 items.
    fn build_cancel_windows(&mut self) {
        for w in &mut self.cancel_windows {
            w.clear();
        }
        let Some((s, i)) = self.entry else { return };
        let bac = Arc::clone(self.active_bac());
        let Some(e) = bac.entry((s as usize, i as usize)) else {
            return;
        };
        for item in e.bcm_callbacks() {
            if item.hdr.duration == 0 {
                continue;
            }
            let start = item.hdr.start_time as u16 as i32;
            let end = start + item.hdr.duration as u16 as i32;
            for (k, bit) in CANCEL_BITS.iter().enumerate() {
                if item.cancel_flags & bit != 0 {
                    self.cancel_windows[k].push((start, end));
                }
            }
        }
    }

    /// `GetCancelWindowCount` (0x1400f4db0), `CommandMobView::HasCancelMask`.
    pub fn cancel_window_count(&self, mask: u32) -> i32 {
        self.cancel_windows[cancel_list_index(mask)].len() as i32
    }

    /// `IsInCancelWindow` (0x1400f5730): `frame` in whole frames.
    pub fn is_in_cancel_window(&self, mask: u32, frame: i32) -> bool {
        self.cancel_windows[cancel_list_index(mask)]
            .iter()
            .any(|&(s, e)| s < e && frame >= s && frame < e)
    }

    /// `CheckBacEntryCondition` (0x1400ee660) for this tick. The conditions on
    /// the throw partner and the camera's focus are not modeled yet and pass.
    pub fn trigger(&self, hdr: &BacItemHeader) -> Trigger {
        self.trigger_from(self.prev_frame, self.frame(), hdr)
    }

    pub fn trigger_from(&self, prev: i32, cur: i32, hdr: &BacItemHeader) -> Trigger {
        item_trigger(prev, cur, hdr, self.end_frame, self.bac.created.is_some())
    }

    /// [`Self::trigger`] for items that [`Self::start_action`] puts on right
    /// away: the first tick does not start them again.
    fn trigger_once(&self, hdr: &BacItemHeader, starting: bool) -> Trigger {
        let prev = if self.prev_frame == -1 && !starting {
            self.fallback_frame
        } else {
            self.prev_frame
        };
        self.trigger_from(prev, self.frame(), hdr)
    }

    /// The active type 0x04 time scale, or 1, in a tick that is `speed` of the
    /// normal one long (0x1400f5110). A negative one counts as positive, but
    /// its last tick stops at its end. Left out: an item that a tick enters
    /// after its start gets a little slower to last as long.
    fn time_scale(&self, speed: f32) -> f32 {
        let Some(e) = self.entry() else { return 1.0 };
        let now = self.frame().max(0) as f32 / 65536.0;
        let mut scale = 1.0;
        for t in &e.types {
            let BacTypeItems::TimeScale(items) = t else {
                continue;
            };
            for item in items {
                match self.trigger(&item.hdr) {
                    Trigger::Inactive => {}
                    Trigger::Enter | Trigger::Stay => {
                        scale = item.time_scale.abs();
                        if item.time_scale < 0.0 && speed > 0.0 {
                            // In whole 16.16 steps: past frame 256 an f32 may round `now` up
                            // to the end, and the action would never get there.
                            let end = item.hdr.start_time as i32 + item.hdr.duration as i32;
                            let left = ((end << 16) - self.frame().max(0)).max(0);
                            scale = scale.min(left as f32 / 65536.0 / speed);
                        }
                    }
                    Trigger::Exit | Trigger::EnterAndExit => scale = 1.0,
                }
            }
            // The next tick must not leap over an item.
            if self.prev_frame == -1 || speed <= 0.0 {
                continue;
            }
            let step = (scale * speed * 65536.0) as i32;
            let (prev, next) = (self.prev_frame + step, self.frame() + step);
            for item in items {
                let hdr = &item.hdr;
                if self.trigger_from(prev, next, hdr) == Trigger::EnterAndExit {
                    scale = (hdr.start_time as f32 - now + hdr.duration as f32 * 0.1) / speed;
                }
            }
        }
        scale
    }

    /// `AdvanceFrame` (0x1400f6b10) on its sequencer-less path. Returns
    /// whether this was the action's first tick.
    pub fn advance(&mut self) -> bool {
        self.advance_by(1.0)
    }

    /// [`Self::advance`] at a share of the normal speed (`Mob::vf38`).
    pub fn advance_by(&mut self, speed: f32) -> bool {
        if !self.is_active() {
            return false;
        }
        if self.rate_override_frames > 0 {
            self.rate_override_frames -= 0x1_0000;
            if self.rate_override_frames <= 0 {
                self.rate_override_frames = 0;
                self.anim_speed = self.rate_after;
            }
        }
        let charge = self.charge;
        let slowed = charge.active && !charge.full_speed;
        let scale = self.time_scale(speed) * self.anim_speed * speed;
        let first = self.frame == -1;
        self.prev_frame = self.frame;
        self.command_frame = self.frame;
        let base = if first {
            self.fallback_frame
        } else {
            self.frame
        };
        // Exact 0x10000 per tick at scale 1, so 60 Hz is bit-exact.
        let step = if slowed {
            // A full charge takes the action from its start to its end.
            (((charge.end - charge.start) as i64) << 16) / charge.ticks as i64
        } else if scale == 1.0 {
            0x1_0000
        } else {
            // Never less than the smallest step, which rounding could take away.
            ((scale * 65536.0) as i64).max(i64::from(scale > 0.0))
        };
        self.frame = base + step.max(0) as i32 + std::mem::take(&mut self.skipped);
        self.wrap_hold_loop();
        self.wrap_loop();
        self.update_blend(speed);
        self.update_layers(Some(speed));
        self.update_gaze(Some(speed));
        first
    }

    /// A tick in which time stands still for the fighter. An action that has
    /// not begun yet shows its first frame.
    pub(crate) fn hold(&mut self) {
        if self.frame == -1 {
            self.advance();
        } else {
            self.prev_frame = self.frame;
            self.command_frame = self.frame;
        }
    }

    /// Whether the fighter is in the air, for clips that start from now on.
    pub(crate) fn set_in_air(&mut self, in_air: bool) {
        self.in_air = in_air;
    }

    /// The flags that a main animation plays with. In the air, a clip that
    /// moves the fighter along any axis also moves it up and down
    /// (`MobAction::vf04`, 0x1400fa6d0), unless its flags say otherwise.
    fn play_flags(&self, index: usize, anim: &BacAnimation) -> u32 {
        let started = self.blend.item == Some(index as u16) && self.blend.in_air;
        let flags = if started && anim.flags & anim_flags::MOVE_MASK != 0 {
            anim.flags | anim_flags::MOVE_Y
        } else {
            anim.flags
        };
        anim_flags::as_played(flags)
    }

    /// Blends the playing clip in by `frames` more (the end of
    /// `CharaAnimation::Calculate`), after starting on a new item.
    fn update_blend(&mut self, frames: f32) {
        let Some((index, &anim)) = self.anim_at(self.frame()) else {
            return;
        };
        if self.blend.item != Some(index as u16) {
            self.blend = ClipBlend {
                item: Some(index as u16),
                holding: true,
                in_air: self.in_air,
                ..ClipBlend::new(anim.blend_weight, anim.blend_time)
            };
            self.pelvis.from = self.pelvis.shown;
        }
        let flags = self.play_flags(index, &anim);
        let mut blend = self.blend;
        blend.weight = (blend.weight + blend.rate * frames).min(1.0);
        if blend.holding {
            // Clips held by the pelvis are not: only a few actions of four
            // characters have them.
            blend.shift = if flags & anim_flags::HOLD_PELVIS != 0 {
                Vec3::ZERO
            } else {
                -self.clip_root(index, &anim)
            };
            blend.holding = blend.weight < 1.0;
        } else if flags & anim_flags::MOVE_MASK != 0 {
            // `Chara::vf59`: with root motion, the other axes let go.
            blend.shift = Vec3::ZERO;
        }
        self.blend = blend;
        let height = self.shared_pelvis_height();
        self.pelvis.shown = self.pelvis.from + (height - self.pelvis.from) * blend.weight;
    }

    /// How high the playing clip has the pelvis above the root, if it is a
    /// shared one, else 0.
    fn shared_pelvis_height(&self) -> f32 {
        let height = |slot| Some(self.slot_pose(slot, Quat::IDENTITY)?.pos_vec3().y);
        match (height(SLOT_PELVIS), height(SLOT_BASE)) {
            (Some(pelvis), Some(base)) if self.plays_shared_clip() => pelvis - base,
            _ => 0.0,
        }
    }

    /// Whether the playing clip was made for a body of the usual size.
    pub(crate) fn plays_shared_clip(&self) -> bool {
        let own = |bank| {
            let skill = skill_bank_slot(bank)?;
            Some(self.active_bac().skill_info[skill].as_ref()?.own_anims)
        };
        self.current_clip()
            .is_some_and(|(bank, ..)| is_shared_bank(bank) && own(bank) != Some(true))
    }

    /// [`Self::shared_pelvis_height`], blended from one clip to the next.
    pub(crate) fn pelvis_height(&self) -> f32 {
        self.pelvis.shown
    }

    /// Starts the action's tail and face animations that begin now, lets go of
    /// the faces that end (`MobAction::vf04`), and moves the others on by
    /// `frames`; `None` when the action starts.
    fn update_layers(&mut self, frames: Option<f32>) {
        let mut layers = self.layers;
        let mut started = [false; LAYER_BANKS.len()];
        // Those of the body and the tail do not start again when the action
        // repeats a part of itself.
        let repeats = self.replay_count > 0;
        for a in self.entry().map_or(&[][..], |e| e.animations()) {
            let trigger = self.trigger_once(&a.hdr, frames.is_none());
            let begins = matches!(trigger, Trigger::Enter | Trigger::EnterAndExit) && !repeats;
            if is_main_layer(a) {
                if begins {
                    layers.iter_mut().for_each(|layer| layer.from = None);
                }
                continue;
            }
            let Some(i) = LAYER_BANKS.iter().position(|&bank| bank == a.ean_type) else {
                continue;
            };
            let layer = &mut layers[i];
            *layer = match trigger {
                _ if i == TAIL => {
                    if !begins || a.ean_index < 0 {
                        continue;
                    }
                    self.start_layer(i, a, *layer)
                }
                Trigger::Enter if a.flags & STOP_LAYER != 0 => SideLayer {
                    playing: false,
                    ..*layer
                },
                Trigger::Enter if a.ean_index >= 0 => self.start_layer(i, a, *layer),
                Trigger::Exit | Trigger::EnterAndExit => layer.relax(),
                _ => continue,
            };
            started[i] = true;
        }
        for (i, layer) in layers.iter_mut().enumerate() {
            if !started[i] {
                layer.advance(frames.unwrap_or(0.0));
            }
            if self.shows_layer(i, layer) {
                layer.shown = Some((layer.clip, layer.frame));
            }
        }
        self.layers = layers;
    }

    /// `Chara::vf20` (0x1402832e0) with the start frame of 0x1400bde60.
    fn start_layer(&self, index: usize, anim: &BacAnimation, old: SideLayer) -> SideLayer {
        let late = match anim.hdr.start_time {
            0 => 0,
            start => self.frame() - ((start as u16 as i32) << 16),
        };
        // A fighter who is grabbed makes faces of their own.
        let bank = self.bac.layer_anims(index);
        let length = || Some(bank?.clip(anim.ean_index)?.frame_count as f32);
        let ClipBlend { weight, rate, .. } = ClipBlend::new(anim.blend_weight, anim.blend_time);
        SideLayer {
            playing: true,
            clip: anim.ean_index,
            frame: if anim.flags & anim_flags::KEEP_FRAME != 0 {
                old.frame
            } else {
                anim.frame_start as u16 as f32 + late as f32 / 65536.0
            },
            end: if anim.frame_end >= 0 {
                anim.frame_end as f32
            } else {
                length().unwrap_or(f32::MAX)
            },
            loop_start: (anim.frame_loop >= 0).then_some(anim.frame_loop as f32),
            speed: anim.speed,
            weight: weight.min(1.0),
            rate,
            flags: anim.flags,
            shown: old.shown,
            from: old.shown,
        }
    }

    /// Whether the body's clip leaves these bones to the layer (`Chara::vf02`,
    /// 0x140284ff0). The tail's: all but the character's own do, and a fighter
    /// who is grabbed plays a clip of the attacker's.
    fn shows_layer(&self, index: usize, layer: &SideLayer) -> bool {
        let grabbed = self.borrowed_bac.is_some();
        let bank = self.current_clip().map(|(bank, ..)| bank);
        let own_anims = || {
            let skill = skill_bank_slot(bank?)?;
            Some(self.bac.skill_info[skill].as_ref()?.own_anims)
        };
        let held = layer.flags & OVER_OWN == 0 && !grabbed && own_anims() == Some(true);
        let body_moves_it = index == TAIL && !grabbed && bank.is_none_or(|bank| bank == CHARA_BANK);
        layer.playing && !held && !body_moves_it
    }

    fn layer_pose(&self, index: usize) -> Option<LayerPose> {
        let layer = &self.layers[index];
        self.shows_layer(index, layer).then_some(LayerPose {
            clip: (layer.clip, layer.frame),
            weight: layer.weight,
            from: layer.from,
        })
    }

    /// The tail animation to draw over [`Self::current_clip`], if any.
    pub fn tail_pose(&self) -> Option<LayerPose> {
        self.layer_pose(TAIL)
    }

    /// The animations of the face and of the forehead to draw over it.
    pub fn face_poses(&self) -> [Option<LayerPose>; 2] {
        [self.layer_pose(1), self.layer_pose(2)]
    }

    /// Starts the action's eye movement that begins now (`MobAction::vf31`),
    /// or else moves the running one on by `frames`; `None` when the
    /// action starts.
    fn update_gaze(&mut self, frames: Option<f32>) {
        let mut gaze = self.gaze.map(|gaze| Gaze {
            elapsed: gaze.elapsed + frames.unwrap_or(0.0),
            ..gaze
        });
        gaze = gaze.filter(|gaze| gaze.elapsed < gaze.hold);
        for t in self.entry().map_or(&[][..], |e| &e.types) {
            let BacTypeItems::EyeMovement(items) = t else {
                continue;
            };
            for item in items {
                let begins = matches!(
                    self.trigger_once(&item.hdr, frames.is_none()),
                    Trigger::Enter | Trigger::EnterAndExit
                );
                if begins && (item.flags & 1 != 0 || self.replay_count <= 0) {
                    gaze = Some(Gaze::new(item));
                }
            }
        }
        self.gaze = gaze;
    }

    /// How far the action moves the pictures of the left and the right pupil,
    /// across and up, for eyes of the usual size.
    pub fn gaze(&self) -> Option<[[f32; 2]; 2]> {
        self.gaze?.offsets()
    }

    /// The colour table of the character that the action shows instead of the
    /// costume's (`MobAction::vf37`). The next action starts without one.
    pub fn toon_table(&self) -> Option<i16> {
        let now = self.frame().max(0) as f32 / 65536.0;
        let types = self.entry()?.types.iter();
        let items = types.flat_map(|t| match t {
            BacTypeItems::ToonColors(items) => &items[..],
            _ => &[],
        });
        let shown = items.filter_map(|item| {
            let hdr = &item.hdr;
            let (start, stop) = (f32::from(hdr.start_time), hdr.end_time() as f32);
            if !is_for(hdr, self.bac.created.is_some()) || hdr.duration <= 0 || now < start {
                return None;
            }
            if now >= stop {
                return Some((stop, item.end));
            }
            let done = (now - start) / f32::from(hdr.duration);
            let ratio = item.start.ratio + (item.end.ratio - item.start.ratio) * done;
            Some((
                start,
                ToonColors {
                    ratio,
                    ..item.start
                },
            ))
        });
        let last = shown.max_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(last.1.table())
    }

    /// Blends the playing clip in from the start, by `rate` per frame
    /// (`MobShareStateRun::StartMotionBlend`).
    pub(crate) fn restart_blend(&mut self, rate: f32) {
        self.blend = ClipBlend {
            weight: rate,
            rate,
            holding: true,
            ..self.blend
        };
        self.pelvis.from = self.pelvis.shown;
    }

    /// The playing clip takes over at once: the last one left the body turned
    /// (`Mob::PlayAction`), and the body has taken that turn over. Flag
    /// 0x4000 still blends.
    pub(crate) fn skip_blend(&mut self) {
        let keeps = |(_, a): (usize, &BacAnimation)| a.flags & anim_flags::BLEND_TURNED != 0;
        if !self.anim_at(self.frame()).is_some_and(keeps) {
            self.blend.weight = 1.0;
        }
    }

    /// The playing clip's share in the pose, from 0 to 1. The rest is what
    /// was drawn before it.
    pub fn blend_weight(&self) -> f32 {
        self.blend.weight
    }

    /// How far the drawn body is moved from where the clip has it, in
    /// character space. Axes in [`anim_flags::pinned_axes`] are not covered:
    /// they do not show the clip's travel at all.
    pub fn root_shift(&self) -> Vec3 {
        self.blend.shift
    }

    /// Shows the action `share` of the way from where it was a tick ago, if
    /// it is the same one.
    pub(crate) fn move_back(&mut self, old: &Self, share: f32) {
        if self.starts != old.starts || self.frame < old.frame {
            return;
        }
        self.frame = old.frame + ((self.frame - old.frame) as f32 * share) as i32;
        self.chest_bend = old.chest_bend.slerp(self.chest_bend, share);
        if self.blend.item == old.blend.item {
            let (new, old) = (&mut self.blend, &old.blend);
            new.weight = old.weight + (new.weight - old.weight) * share;
            new.shift = old.shift.lerp(new.shift, share);
        }
        self.pelvis.shown = old.pelvis.shown + (self.pelvis.shown - old.pelvis.shown) * share;
    }

    /// Where the clip has `b_C_Base` now.
    fn clip_root(&self, index: usize, anim: &BacAnimation) -> Vec3 {
        let Some(clip) = self.active_bac().clip_of(anim, self.active_skill_slot) else {
            return Vec3::ZERO;
        };
        clip.base_at(self.local_anim_frame(index, anim, self.frame()))
    }

    /// The charge frames set by the action's type 0x06 or 0x19 items, if any:
    /// from which frame the button must be held, and where the charge ends.
    pub(crate) fn charge_window(&mut self) -> Option<ChargeWindow> {
        let set = self.entry().and_then(|e| {
            e.types.iter().find_map(|t| {
                let (items, to_command) = match t {
                    BacTypeItems::ChargeA(items) => (items, false),
                    BacTypeItems::ChargeB(items) => (items, true),
                    _ => return None,
                };
                let item = items
                    .iter()
                    .find(|i| i.hdr.duration != 0 && self.trigger(&i.hdr).is_active())?;
                Some((*item, to_command))
            })
        });
        if let Some((item, to_command)) = set {
            let start = item.hdr.start_time as i32;
            self.charge.full_speed |= item.mode == 1;
            self.charge.to_command = to_command;
            self.charge.start = start << 16;
            self.charge.end = (start + item.hdr.duration as i32) << 16;
            self.charge.ticks = (item.loop_frame as i32) << 16;
        }
        let c = &self.charge;
        (c.start < c.end && c.ticks > 0).then_some(ChargeWindow {
            start: c.start,
            end: c.end,
            stops_at_end: !c.full_speed,
            to_command: c.to_command,
        })
    }

    /// One tick of `MobCharge` (0x140105950): `held` and `at_end` are what
    /// `Command::update_hold_release_cancel` reports for the window. Once
    /// the charge is let go or full, returns the share of it reached. One
    /// that leads to a command ends within its frames even if it never began
    /// (`MobCancelCharge::Update`, 0x140105840).
    pub(crate) fn update_charge(&mut self, mut held: bool, mut at_end: bool) -> Option<f32> {
        if held && !self.charge.active {
            self.charge.active = true;
            self.charge.elapsed = 0;
            self.frame = self.charge.start;
        } else if held {
            self.charge.elapsed += 0x1_0000;
            if self.charge.elapsed >= self.charge.ticks {
                at_end = true;
                held = false;
            }
        }
        let c = &self.charge;
        let ends_unbegun = c.to_command && (c.start..=c.end).contains(&self.frame);
        if held || !(c.active || ends_unbegun) {
            return None;
        }
        self.charge.active = false;
        if !self.charge.to_command {
            self.frame = self.frame.min(self.charge.end);
        }
        Some(if at_end {
            1.0
        } else {
            self.charge.elapsed as f32 / self.charge.ticks as f32
        })
    }

    /// How many frames the current attack has been charged for, while its
    /// button stays down.
    pub fn charge_time(&self) -> Option<i32> {
        self.charge.active.then_some(self.charge.elapsed >> 16)
    }

    /// `Mob::ReplaceAction` (0x1400c4340): goes on with `action_id` from the
    /// frame the current action is at.
    pub(crate) fn replace_action(&mut self, action_id: i32) {
        let frame = self.frame();
        self.start_action(action_id);
        self.frame = frame;
        self.prev_frame = frame - 1;
    }

    /// The type 0x0f items of function 6 hide the body (`Mob +0x74 & 1`),
    /// as a vanish does.
    pub fn is_hidden(&self) -> bool {
        self.runs_function(functions::HIDE)
    }

    /// `Mob +0x54 & 0x10000000`: attacks do not turn after the fighter, as
    /// during side steps and vanishes.
    pub fn is_untracked(&self) -> bool {
        self.runs_function(functions::UNTRACKED)
    }

    /// Whether the action hides the other fighters once a recorded camera
    /// shows it.
    pub fn wants_to_be_alone(&self) -> bool {
        self.runs_function(functions::ALONE)
    }

    /// How the action splits the picture now. Of several at once, the first counts.
    pub fn splits_picture(&self) -> Option<PictureSplit> {
        let split = self.running_functions(functions::SPLIT).next()?;
        let [angle, x, y, x2, y2] = split.params;
        Some(PictureSplit {
            angle,
            offsets: [[x, y], [x2, y2]],
            elapsed: (self.raw_frame() >> 16) - i32::from(split.hdr.start_time),
        })
    }

    /// The rocks that the action has come loose around the fighter, and lifts.
    pub fn lifts_rocks(&self) -> Option<LooseRocks> {
        // The game asks for a flag of the fighter (`Mob +0xb0 & 0x10`) if this parameter is 1.
        // Only one stance has it, and what the flag says is not known.
        let is_plain = |f: &&BacFunction, condition: usize| f.params[condition] < 1.0;
        let own = (self.running_functions(functions::LIFT_ROCKS_AS))
            .find(|f| is_plain(f, 3))
            .map(|f| LooseRocks {
                chance: if (0.0..=1.0).contains(&f.params[0]) {
                    f.params[0]
                } else {
                    1.0
                },
                life: if f.params[1] > 0.0 {
                    f.params[1]
                } else {
                    LooseRocks::default().life
                },
                may_vanish: f.params[2] > 0.0,
            });
        own.or_else(|| {
            (self.running_functions(functions::LIFT_ROCKS))
                .find(|f| is_plain(f, 0))
                .map(|_| LooseRocks::default())
        })
    }

    /// Whether the action is where it blows loose rocks away, which is mostly a single frame.
    ///
    /// The game does nothing if an update goes past all of it (0x1400fdde8). Here that happens to
    /// some charges whose ends run faster, in part because the fractions of their frames differ
    /// from the game's (see [`Self::time_scale`]), so it counts.
    pub fn blows_rocks(&self) -> bool {
        self.entry().is_some_and(|e| {
            e.functions().iter().any(|f| {
                f.func_type == functions::BLOW_ROCKS
                    && !matches!(self.trigger(&f.hdr), Trigger::Inactive | Trigger::Exit)
            })
        })
    }

    /// Whether the action is inside a type 0x0f item of this function.
    fn runs_function(&self, func_type: u16) -> bool {
        self.running_functions(func_type).next().is_some()
    }

    /// The type 0x0f items of this function that the action is inside of.
    pub(crate) fn running_functions(&self, func_type: u16) -> impl Iterator<Item = &BacFunction> {
        let items = self.entry().map_or(&[][..], |e| e.functions());
        items.iter().filter(move |i| {
            i.func_type == func_type
                && matches!(self.trigger(&i.hdr), Trigger::Enter | Trigger::Stay)
        })
    }

    /// Whether the action has started and not run yet.
    pub(crate) fn is_new(&self) -> bool {
        self.is_active() && self.prev_frame == -1
    }

    /// Whether the action has run for a tick since it started.
    pub(crate) fn is_posed(&self) -> bool {
        self.is_active() && self.prev_frame != -1
    }

    /// Where the clip has turned the body's +Z (x and z) at the action's
    /// frame. `Mob::vf38` poses the body and reads the frame together, before
    /// the next commands and the tracking.
    fn root_forward(&self) -> (f32, f32) {
        let frame = self.frame();
        if !self.is_posed() {
            return (0.0, 1.0);
        }
        self.anim_at(frame)
            .and_then(|(index, anim)| {
                let clip = self.active_bac().clip_of(anim, self.active_skill_slot)?;
                Some(clip.base_forward_at(self.local_anim_frame(index, anim, frame)))
            })
            .unwrap_or((0.0, 1.0))
    }

    /// How far the clip has turned the body, in radians about the vertical
    /// (`Mob::TurnToRoot`).
    pub fn root_yaw(&self) -> f32 {
        let (x, z) = self.root_forward();
        math::atan2(x, z)
    }

    /// The same turn as an attack's tracking reads it: the middle one of
    /// three Euler angles (0x1400afb10), which stays within a quarter turn.
    /// A clip that has turned right around counts as not turned.
    pub fn root_yaw_folded(&self) -> f32 {
        let (x, _) = self.root_forward();
        math::atan2(x, (1.0 - x * x).max(0.0).sqrt())
    }

    /// Past the end, an action whose last animation loops goes back to the
    /// loop frame. The game reads the action frame back from the animation
    /// sequencer, so a looping clip loops the whole timeline; items that
    /// span the loop point stay active.
    fn wrap_loop(&mut self) {
        let Some(e) = self.entry() else { return };
        let (Some(first), Some(last)) = (self.first_anim, self.last_anim) else {
            return;
        };
        let a = &e.animations()[last as usize];
        if a.frame_loop < 0 {
            return;
        }
        let mut loop_at = a.hdr.start_time as u16 as i32 + a.frame_loop as i32;
        if last != first {
            loop_at -= a.frame_start as i32;
        }
        let loop_fixed = loop_at << 16;
        let span = self.end_frame - loop_fixed;
        if span <= 0 {
            return;
        }
        while self.frame > self.end_frame {
            self.replay(loop_fixed, self.end_frame);
        }
    }

    /// Goes back from past `end` to `start` (16.16 frames).
    fn replay(&mut self, start: i32, end: i32) {
        self.frame -= end - start;
        self.prev_frame -= end - start;
        self.replay_start = start;
        self.replay_end = end;
        self.replay_count += 1;
    }

    /// The part of the action (16.16 frames) that repeats while the button
    /// stays down: its first type 0x0f function 0x00 or 0x22
    /// (`MobAction::vf22`).
    fn hold_loop(&self) -> Option<(i32, i32)> {
        let item = self.hold_loop_item()?;
        let start = i32::from(item.hdr.start_time);
        let end = start + i32::from(item.hdr.duration);
        Some((start << 16, end << 16))
    }

    fn hold_loop_item(&self) -> Option<&BacFunction> {
        self.entry()?.functions().iter().find(|i| {
            matches!(
                i.func_type,
                functions::HOLD_LOOP | functions::HOLD_LOOP_SKIP
            ) && i.hdr.duration != 0
        })
    }

    fn wrap_hold_loop(&mut self) {
        if !self.hold_loop_on {
            return;
        }
        if let Some((start, end)) = self.hold_loop()
            && end > start
        {
            while self.frame > end {
                self.replay(start, end);
            }
        }
    }

    /// The first frame of the loop that is still on (16.16).
    pub(crate) fn hold_loop_start(&self) -> Option<i32> {
        let (start, _) = self.hold_loop().filter(|_| self.hold_loop_on)?;
        Some(start)
    }

    /// The button is up: the action goes on past the loop. Function 0x22
    /// goes right to the loop's end (0x1400eeee0): two frames before it, which
    /// the next step makes up for, so that nothing at the end is left out.
    pub(crate) fn end_hold_loop(&mut self) {
        const BEFORE: i32 = 2 << 16;
        self.hold_loop_on = false;
        let skips = |i: &BacFunction| i.func_type == functions::HOLD_LOOP_SKIP;
        if self.hold_loop_item().is_some_and(skips)
            && let Some((_, end)) = self.hold_loop()
            && end > BEFORE
        {
            self.frame = end - BEFORE;
            self.prev_frame = self.frame;
            self.skipped = BEFORE;
        }
    }

    /// The main animation playing now, for the renderer: its EAN type and
    /// index, its local clip frame, and its BAC flags.
    pub fn current_clip(&self) -> Option<(i16, i16, f32, u32)> {
        if !self.is_active() {
            return None;
        }
        let (i, a) = self.anim_at(self.frame())?;
        Some((
            own_bank(a.ean_type, self.active_skill_slot),
            a.ean_index,
            self.local_anim_frame(i, a, self.frame()),
            self.play_flags(i, a),
        ))
    }

    /// `GetPassedFrames`: how much of an item's window this tick covered.
    pub(crate) fn passed_frames(&self, hdr: &BacItemHeader, trigger: Trigger) -> f32 {
        let start = (hdr.start_time as u16 as i32) << 16;
        let end = start.wrapping_add((hdr.duration as u16 as i32) << 16);
        let start = start.max(self.fallback_frame);
        let passed = match trigger {
            Trigger::Inactive => 0,
            Trigger::Enter => self.frame() - start,
            Trigger::Stay => self.frame() - self.prev_frame,
            Trigger::Exit => end - self.prev_frame,
            Trigger::EnterAndExit => end - start,
        };
        passed as f32 / 65536.0
    }

    /// Whether the cursor has passed the end of the action.
    pub fn is_finished(&self) -> bool {
        self.is_active() && self.frame() >= self.end_frame
    }

    /// `HasActionEntry` (0x1400ef470): some loaded BAC holds `action_id`.
    pub fn has_action(&self, action_id: i32) -> bool {
        self.next_active_bac().resolve(action_id).is_some()
    }

    /// `HasType0EFlag2`: `action_id` picks its ground or air version without
    /// looking at the target.
    pub fn ignores_target_height(&self, action_id: i32) -> bool {
        let bac = self.next_active_bac();
        let Some(entry) = bac.resolve(action_id).and_then(|at| bac.entry(at)) else {
            return false;
        };
        entry.types.iter().any(|t| match t {
            BacTypeItems::MobStatusFlags(v) => v.iter().any(|i| i.flags & 2 != 0),
            _ => false,
        })
    }

    /// `IsCurrentAnimFinished` (0x1400ef230): the last animation item is
    /// playing and its clip has run out. The game asks the animation
    /// sequencer, which never finishes a looping clip; here a last item
    /// with a loop frame and a loaded clip never finishes, and otherwise the
    /// action's end frame stands in for the clip's end.
    ///
    /// The sequencer finishes when `Mob::vf38` moves the clip on, after the
    /// states have looked. So they see it a tick after the clip got to its
    /// end, as with [`Self::command_frame`].
    pub fn is_current_anim_finished(&self) -> bool {
        if !self.is_active() {
            return true;
        }
        let frame = self.command_frame();
        match self.anim_at(frame) {
            Some((i, _)) if Some(i as u16) != self.last_anim => false,
            Some((_, a)) if a.frame_loop >= 0 => false,
            _ => frame >= self.end_frame,
        }
    }

    /// Whether the playing clip starts over at its end.
    pub(crate) fn plays_a_loop(&self) -> bool {
        self.is_active()
            && (self.anim_at(self.frame())).is_some_and(|(_, anim)| anim.frame_loop >= 0)
    }

    /// 0x1400867c0: nothing plays that has to end first.
    pub(crate) fn is_idle_clip(&self) -> bool {
        self.plays_a_loop() || self.is_current_anim_finished()
    }

    /// The animation item playing at 16.16 `frame` (`m_curAnimD8`): the
    /// last one that has started.
    fn anim_at(&self, frame: i32) -> Option<(usize, &BacAnimation)> {
        let e = self.entry()?;
        e.animations()
            .iter()
            .enumerate()
            .rev()
            .find(|(_, a)| is_main_layer(a) && (a.hdr.start_time as u16 as i32) << 16 <= frame)
    }

    /// `ComputeLocalAnimFrame` (0x1400ee4c0): the clip frame of `anim` at
    /// timeline `frame`, as a float.
    fn local_anim_frame(&self, index: usize, anim: &BacAnimation, frame: i32) -> f32 {
        let mut f = frame - ((anim.hdr.start_time as u16 as i32) << 16);
        if Some(index as u16) != self.first_anim {
            f += (anim.frame_start as i32) << 16;
        }
        f as f32 / 65536.0
    }

    /// This tick's root motion in character space (XV2 axes: `-Z` is the
    /// character's forward): how far `b_C_Base` moved between the previous
    /// and the current frame, on the axes the animation's `MOVE_*` flags
    /// allow (`Mob::GetRootMotion`, 0x1400e1a80). Its flag 0x8000, which
    /// turns the motion round for some throws of large characters, is not
    /// ported.
    pub fn root_motion(&self) -> Vec3 {
        if !self.is_active() {
            return Vec3::ZERO;
        }
        let cur = self.frame();
        let Some((index, anim)) = self.anim_at(cur) else {
            return Vec3::ZERO;
        };
        let mask = self.play_flags(index, anim) & anim_flags::MOVE_MASK;
        if mask == 0 {
            return Vec3::ZERO;
        }
        let Some(clip) = self.active_bac().clip_of(anim, self.active_skill_slot) else {
            return Vec3::ZERO;
        };
        let end = if anim.frame_end >= 0 {
            anim.frame_end as f32
        } else {
            clip.frame_count.saturating_sub(1) as f32
        };
        // Past its end, a clip with a loop frame wraps back to it (counting
        // the laps); any other clip holds its last frame.
        let start_loop = anim.frame_loop as f32;
        let wrap = |f: f32| -> (f32, f32) {
            if anim.frame_loop >= 0 && end > start_loop && f > end {
                let span = end - start_loop;
                let laps = ((f - start_loop) / span).floor();
                (f - laps * span, laps)
            } else {
                (f.min(end), 0.0)
            }
        };
        let (now, now_laps) = wrap(self.local_anim_frame(index, anim, cur));
        // On the item's first tick, measure from the clip's start frame.
        let (prev, prev_laps) = match self.anim_at(self.prev_frame) {
            Some((i, a)) if self.prev_frame != -1 && i == index => {
                wrap(self.local_anim_frame(i, a, self.prev_frame))
            }
            _ => (anim.frame_start as f32, 0.0),
        };
        let lap = clip.base_at(end) - clip.base_at(start_loop);
        let d = clip.base_at(now) - clip.base_at(prev) + lap * (now_laps - prev_laps);
        let keep = |bit: u32, v: f32| if mask & bit != 0 { v } else { 0.0 };
        let kept = Vec3::new(
            keep(anim_flags::MOVE_X, d.x),
            keep(anim_flags::MOVE_Y, d.y),
            keep(anim_flags::MOVE_Z, d.z),
        );
        kept * Vec3::from(self.bac.root_scale)
    }

    /// How many action frames of an item's window this tick covers. An
    /// action's first tick covers none, or one if `preview` is set
    /// (`PreviewMovementAtOffset`, which the movement states call so that a
    /// new action moves the body at once).
    pub fn frames_in(&self, hdr: &BacItemHeader, preview: bool) -> f32 {
        let cur = self.frame();
        let start = ((hdr.start_time as u16 as i32) << 16).max(self.fallback_frame);
        let stop = ((hdr.start_time as u16 as i32) << 16) + ((hdr.duration as u16 as i32) << 16);
        let covered = match self.trigger(hdr) {
            Trigger::Inactive => 0,
            Trigger::Enter if self.prev_frame == -1 && preview => 0x1_0000,
            Trigger::Enter => cur - start,
            Trigger::Stay => cur - self.prev_frame,
            Trigger::Exit => stop - self.prev_frame,
            Trigger::EnterAndExit => stop - start,
        };
        covered.max(0) as f32 / 65536.0
    }

    /// The movement items (type 0x02) active this tick, in the order the
    /// game applies them (`Mob::ApplyMovement`, 0x1400d2470). The distance
    /// follows the action's own frames, so a slowed-down action covers the
    /// same ground.
    pub fn movement_steps(&self, preview: bool) -> Vec<MovementStep> {
        let items = self.entry().map_or(&[][..], |e| e.movements());
        items
            .iter()
            .filter_map(|m| {
                let trigger = self.trigger(&m.hdr);
                if !trigger.is_active() {
                    return None;
                }
                let raw_start = (m.hdr.start_time as u16 as i32) << 16;
                let end_fixed = raw_start + ((m.hdr.duration as u16 as i32) << 16);
                let start_fixed = raw_start.max(self.fallback_frame);
                let mut since = (self.frame() - start_fixed).max(0) as i64;
                if self.replay_count > 0
                    && self.replay_end <= end_fixed
                    && self.replay_start >= start_fixed
                {
                    let hi = end_fixed.min(self.replay_end);
                    let lo = start_fixed.max(self.replay_start);
                    let span = (hi - lo).max(0) as i64;
                    since += span * self.replay_count as i64;
                }
                let accel = Vec3::from(m.accel);
                Some(MovementStep {
                    flags: m.flags,
                    vel: Vec3::from(m.vel) + accel * (since as f32 / 65536.0),
                    accel,
                    frames: self.frames_in(&m.hdr, preview),
                    trigger,
                })
            })
            .collect()
    }
}

/// Hitbox items (type 0x01); see [`crate::hit`].
impl MobAction {
    /// The hitbox items live this tick, with their index in the entry: the
    /// tests at the top of `vf05`'s loop (0x1400f7110).
    pub fn active_hitboxes(&self) -> Vec<(u16, BacHitbox)> {
        let Some(e) = self.entry() else {
            return Vec::new();
        };
        e.hitboxes()
            .iter()
            .enumerate()
            .map(|(i, item)| (i as u16, *item))
            .filter(|(i, item)| {
                let once = item.hitbox_flags & crate::hit::item_flags::ONCE != 0;
                let spent = (once || self.spends_hitboxes) && self.hitbox_has_hit.contains(i);
                !spent && !matches!(self.trigger(&item.hdr), Trigger::Inactive | Trigger::Exit)
            })
            .collect()
    }

    /// `GetOrAllocHitId` (0x1400f4df0): an item keeps one hit id for as long
    /// as the action runs.
    pub(crate) fn hit_id(&mut self, item: u16, alloc: impl FnOnce() -> u32) -> u32 {
        *self.hitbox_ids.entry(item).or_insert_with(alloc)
    }

    /// The one fighter a tracking hitbox can hit: whoever was locked on to
    /// when the item started (`SetLockTargetSlot`).
    pub(crate) fn lock_target_slot(&mut self, item: u16, current: i16) -> i16 {
        *self.lock_targets.entry(item).or_insert(current)
    }

    /// `OnHitboxHit` (0x1400f5be0).
    pub(crate) fn on_hitbox_hit(&mut self, item: u16) {
        self.hitbox_has_hit.insert(item);
    }

    /// Hitboxes that have hit are over until the next action.
    pub(crate) fn spend_hitboxes(&mut self) {
        self.spends_hitboxes = true;
    }

    /// How the chest is turned to the target, in its own axes and on top of
    /// the clip.
    pub fn chest_bend(&self) -> Quat {
        self.chest_bend
    }

    /// Where the bone in body slot `slot` is in the playing clip, relative
    /// to the fighter's feet and facing. `None` if the rig has no such bone.
    pub fn slot_transform(&self, slot: u16) -> Option<BoneTransform> {
        self.slot_pose(slot, self.chest_bend)
    }

    /// [`Self::slot_transform`] of a body that tilts up by `pitch`: the game
    /// turns the pelvis (`Chara::vf03`), so all that hangs on it goes round.
    pub(crate) fn tilted_slot_transform(&self, slot: u16, pitch: f32) -> Option<BoneTransform> {
        self.slot_transform(slot)
            .map(|t| self.tilted(slot, t, pitch))
    }

    /// The chest as the clip and the tilt have it, before it bends: its
    /// rotation in character space, and relative to its parent.
    pub(crate) fn chest_turn(&self, pitch: f32) -> Option<(Quat, Quat)> {
        let whole = self.slot_pose(SLOT_CHEST, Quat::IDENTITY)?;
        let whole = self.tilted(SLOT_CHEST, whole, pitch);
        let rig = self.bac.rig.as_ref()?;
        let bone = rig.slot(SLOT_CHEST)?;
        let by_name = self.borrowed_bac.is_some();
        let own = match self.playing_clip() {
            Some((clip, frame, pinned)) => rig.local(bone, &clip.bones, frame, pinned, by_name),
            None => rig.local(bone, &[], 0.0, 0, false),
        };
        Some((whole.rot_quat().normalize(), own.rot_quat().normalize()))
    }

    /// The clip, its frame and the axes on which it moves the fighter.
    fn playing_clip(&self) -> Option<(&ClipMotion, f32, u32)> {
        let (ty, index, frame, flags) = self.current_clip()?;
        let clip = self.active_bac().anim_bank(ty)?.clip(index)?;
        Some((clip, frame, anim_flags::pinned_axes(flags)))
    }

    fn tilted(&self, slot: u16, mut t: BoneTransform, pitch: f32) -> BoneTransform {
        let Some(rig) = self.bac.rig.as_ref().filter(|_| pitch != 0.0) else {
            return t;
        };
        let (Some(bone), Some(pelvis)) = (rig.slot(slot), rig.slot(SLOT_PELVIS)) else {
            return t;
        };
        if rig.hangs_on(bone, pelvis)
            && let Some(middle) = self.slot_transform(SLOT_PELVIS)
        {
            let middle = middle.pos_vec3();
            let turn = math::axis_angle(Vec3::X, pitch);
            let at = middle + turn * (t.pos_vec3() - middle);
            t.position[..3].copy_from_slice(&at.to_array());
            t.rotation = (turn * t.rot_quat()).to_array();
        }
        t
    }

    /// Where the playing clip has the bone in body slot `slot`, with the way the
    /// fighter itself goes along (`Skeleton::GetNodeGlobalTransform`).
    pub(crate) fn slot_in_clip(&self, slot: u16) -> Option<BoneTransform> {
        let rig = self.bac.rig.as_ref()?;
        let bone = rig.slot(slot)?;
        let (clip, frame, _) = self.playing_clip()?;
        Some(if self.borrowed_bac.is_some() {
            rig.global_by_name(bone, &clip.bones, frame, 0, self.chest_bend)
        } else {
            rig.global(bone, &clip.bones, frame, 0, self.chest_bend)
        })
    }

    fn slot_pose(&self, slot: u16, bend: Quat) -> Option<BoneTransform> {
        let rig = self.bac.rig.as_ref()?;
        let bone = rig.slot(slot)?;
        let playing = self.playing_clip();
        let mut out = match playing {
            Some((clip, frame, pinned)) if self.borrowed_bac.is_some() => {
                rig.global_by_name(bone, &clip.bones, frame, pinned, bend)
            }
            Some((clip, frame, pinned)) => rig.global(bone, &clip.bones, frame, pinned, bend),
            None => rig.global(bone, &[], 0.0, 0, bend),
        };
        if let Some((_, _, pinned)) = playing {
            for (axis, shift) in self.root_shift().to_array().into_iter().enumerate() {
                if pinned & (1 << axis) == 0 {
                    out.position[axis] += shift;
                }
            }
        }
        Some(out)
    }
}

/// `Chara::vf105` (0x140281880): EAN types 9 to 11 (faces and tails), 21 and
/// 22 play on layers of their own, which `Mob::PlayAction` clears together,
/// and never drive the body or the timeline.
fn is_main_layer(a: &BacAnimation) -> bool {
    !matches!(a.ean_type, 9..=11 | 21 | 22)
}

fn max_item_end(t: &BacTypeItems) -> i32 {
    fn end(h: &BacItemHeader) -> i32 {
        h.start_time as u16 as i32 + h.duration as u16 as i32
    }
    macro_rules! max_of {
        ($v:expr) => {
            $v.iter().map(|i| end(&i.hdr)).max().unwrap_or(0)
        };
    }
    match t {
        BacTypeItems::Animation(v) => max_of!(v),
        BacTypeItems::Hitbox(v) => max_of!(v),
        BacTypeItems::Movement(v) => max_of!(v),
        BacTypeItems::TimeScale(v) => max_of!(v),
        BacTypeItems::BcmCallback(v) => max_of!(v),
        BacTypeItems::ThrowHandler(v) => max_of!(v),
        _ => 0,
    }
}

impl Checksum for MobAction {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            bac: _, // static data
            borrowed_bac,
            next_bac,
            action_id,
            prev_action_id,
            entry,
            action_change_count,
            prev_frame,
            command_frame,
            frame,
            first_anim,
            last_anim,
            fallback_frame,
            end_frame,
            cancel_windows,
            active_skill_slot,
            anim_speed,
            rate_override_frames,
            rate_after,
            hitbox_has_hit,
            spends_hitboxes,
            hitbox_ids,
            lock_targets,
            starts,
            replay_count,
            replay_start,
            replay_end,
            charge,
            hold_loop_on,
            skipped,
            blend,
            pelvis,
            layers,
            gaze,
            in_air,
            chest_bend,
        } = self;
        for v in chest_bend.to_array() {
            v.checksum(h);
        }
        let ClipBlend {
            item,
            weight,
            rate,
            holding,
            shift,
            in_air: clip_in_air,
        } = blend;
        let PelvisHeight { shown, from } = pelvis;
        shown.checksum(h);
        from.checksum(h);
        for layer in layers {
            layer.checksum(h);
        }
        gaze.is_some().checksum(h);
        if let Some(gaze) = gaze {
            let Gaze {
                from,
                to,
                turn,
                hold,
                elapsed,
            } = gaze;
            for (direction, far) in [from, to] {
                direction.checksum(h);
                far.checksum(h);
            }
            for v in [turn, hold, elapsed] {
                v.checksum(h);
            }
        }
        in_air.checksum(h);
        clip_in_air.checksum(h);
        item.checksum(h);
        weight.checksum(h);
        rate.checksum(h);
        holding.checksum(h);
        shift.checksum(h);
        borrowed_bac.is_some().checksum(h);
        // Only while it waits, so that fighters without a form hash as before.
        if next_bac.is_some() {
            true.checksum(h);
        }
        action_id.checksum(h);
        prev_action_id.checksum(h);
        entry.map(|(s, i)| (s as u32) << 16 | i as u32).checksum(h);
        action_change_count.checksum(h);
        prev_frame.checksum(h);
        command_frame.checksum(h);
        frame.checksum(h);
        first_anim.checksum(h);
        last_anim.checksum(h);
        fallback_frame.checksum(h);
        end_frame.checksum(h);
        for w in cancel_windows {
            w.len().checksum(h);
            for &(s, e) in w {
                s.checksum(h);
                e.checksum(h);
            }
        }
        active_skill_slot.checksum(h);
        anim_speed.checksum(h);
        rate_override_frames.checksum(h);
        rate_after.checksum(h);
        hitbox_has_hit.checksum(h);
        spends_hitboxes.checksum(h);
        hitbox_ids.checksum(h);
        lock_targets.checksum(h);
        starts.checksum(h);
        hold_loop_on.checksum(h);
        skipped.checksum(h);
        replay_count.checksum(h);
        replay_start.checksum(h);
        replay_end.checksum(h);
        let Charge {
            start,
            end,
            ticks,
            full_speed,
            to_command,
            active,
            elapsed,
        } = charge;
        start.checksum(h);
        end.checksum(h);
        ticks.checksum(h);
        full_speed.checksum(h);
        to_command.checksum(h);
        active.checksum(h);
        elapsed.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hdr(start: i16, duration: i16) -> BacItemHeader {
        BacItemHeader {
            start_time: start,
            duration,
            unk04: 0,
            cond_flags: 0,
        }
    }

    const F: i32 = 0x1_0000;

    #[test]
    fn a_clips_travel_is_drawn_only_on_free_axes() {
        assert_eq!(anim_flags::pinned_axes(0), 0);
        // The heavy stamina break: a clip that leaps 2 m, held in place.
        assert_eq!(anim_flags::pinned_axes(0x1c00), 0b111);
        assert_eq!(anim_flags::pinned_axes(0x800), 0b010);
        assert_eq!(anim_flags::pinned_axes(anim_flags::MOVE_Z | 0x400), 0b101);
        assert_eq!(anim_flags::pinned_axes(0x8000), 0);
    }

    #[test]
    fn trigger_matches_the_game() {
        let h = hdr(5, 3); // frames [5, 8)
        let end = 40 * F;
        assert_eq!(
            item_trigger(3 * F, 4 * F, &h, end, false),
            Trigger::Inactive
        );
        assert_eq!(item_trigger(4 * F, 5 * F, &h, end, false), Trigger::Enter);
        let only = |cond_flags| BacItemHeader { cond_flags, ..h };
        let created = only(cond_flags::SELF_FLAG_B0_SET);
        assert_eq!(
            item_trigger(4 * F, 5 * F, &created, end, false),
            Trigger::Inactive
        );
        let others = only(cond_flags::SELF_FLAG_B0_CLEAR);
        assert_eq!(
            item_trigger(4 * F, 5 * F, &others, end, false),
            Trigger::Enter
        );
        let as_created = |hdr| item_trigger(4 * F, 5 * F, hdr, end, true);
        assert_eq!(as_created(&created), Trigger::Enter);
        assert_eq!(as_created(&others), Trigger::Inactive);
        assert_eq!(as_created(&h), Trigger::Enter);
        assert_eq!(item_trigger(5 * F, 6 * F, &h, end, false), Trigger::Stay);
        assert_eq!(item_trigger(7 * F, 8 * F, &h, end, false), Trigger::Exit);
        assert_eq!(
            item_trigger(8 * F, 9 * F, &h, end, false),
            Trigger::Inactive
        );
        assert_eq!(
            item_trigger(4 * F, 9 * F, &h, end, false),
            Trigger::EnterAndExit
        );
        assert_eq!(item_trigger(-1, 5 * F, &h, end, false), Trigger::Enter);
        // A window that reaches the action's end stays open.
        assert_eq!(item_trigger(7 * F, 8 * F, &h, 8 * F, false), Trigger::Stay);
        assert_eq!(
            item_trigger(4 * F, 5 * F, &hdr(5, 0), end, false),
            Trigger::Inactive
        );
    }

    #[test]
    fn skills_have_banks_of_their_own() {
        let mut set = BacSet {
            chara_anims: Some(AnimBank::default()),
            ..Default::default()
        };
        set.skill_anims[6] = Some(AnimBank {
            clips: vec![None; 3],
        });
        set.skill_cameras[6] = Some(CameraBank::default());
        let clips = |ean_type, skill| Some(set.anim_bank(own_bank(ean_type, skill))?.clips.len());
        assert_eq!(clips(5, 6), Some(0));
        assert_eq!(clips(12 + 6, -1), Some(3));
        // The skill in use.
        assert_eq!(clips(-2, 6), Some(3));
        assert_eq!(clips(-2, 5), None);
        assert_eq!(clips(-2, -1), None);
        assert_eq!(skill_bank_slot(20), Some(8));
        assert_eq!((skill_bank_slot(11), skill_bank_slot(21)), (None, None));
        assert!(set.camera_bank(5, 6).is_some());
        assert!(set.camera_bank(5, -1).is_none());
        assert!(set.camera_bank(5, 0).is_none());
    }

    #[test]
    fn cancel_lists_follow_the_lowest_bit() {
        assert_eq!(cancel_list_index(1 << 7), 5);
        assert_eq!(cancel_list_index(1 << 21 | 1 << 2), 2);
        assert_eq!(cancel_list_index(1 << 5), 0);
    }

    #[test]
    fn plays_a_demo_action_to_its_end() {
        use crate::scenario::{DEMO_ACTION_LENGTH, DEMO_CANCEL_FROM, demo_bac};
        let mut a = MobAction::new(Arc::new(BacSet::with_chara(demo_bac())));
        assert!(
            !MobAction::new(Arc::new(BacSet::default())).start_action(30),
            "no BAC is loaded"
        );
        // No BAC holds 5000: `ResolveBacFile` falls back to slot 0, entry 0.
        assert!(a.start_action(5000));
        assert!(a.start_action(30));
        assert_eq!(a.end_frame(), (DEMO_ACTION_LENGTH as i32) << 16);
        assert_eq!(a.movement_steps(false)[0].vel, Vec3::new(0.0, 0.0, -0.3));
        // The first tick covers no time yet, unless the state asks for it.
        assert_eq!(a.movement_steps(false)[0].offset(), Vec3::ZERO);
        assert_eq!(a.movement_steps(true)[0].frames, 1.0);
        assert_eq!(a.cancel_window_count(0x100), 1);
        assert_eq!(a.cancel_window_count(0x8), 0);
        let mut ticks = 0;
        while !a.is_finished() {
            a.advance();
            ticks += 1;
            let f = a.frame() >> 16;
            let open = (DEMO_CANCEL_FROM as i32..DEMO_ACTION_LENGTH as i32).contains(&f);
            assert_eq!(a.is_in_cancel_window(0x100, f), open);
        }
        assert_eq!(ticks, DEMO_ACTION_LENGTH as i32);
        assert!(a.movement_steps(false).is_empty());
    }
    #[test]
    fn root_motion_follows_the_base_bone_on_flagged_axes() {
        use crate::scenario::{DEMO_ACTION_LENGTH, demo_bac};
        use toki_formats::bac::BacTypeItems;
        let mut bac = demo_bac();
        for t in &mut bac.entries[30].types {
            if let BacTypeItems::Animation(anims) = t {
                anims[0].flags = anim_flags::MOVE_Z;
            }
        }
        // b_C_Base walks 0.1 forward (-Z) and 0.05 up per frame; only Z is
        // flagged, so Y must not move the character.
        let len = DEMO_ACTION_LENGTH as u32;
        let clip = ClipMotion {
            frame_count: len + 1,
            base: Some(KeyframeTrack {
                frames: vec![0, len],
                values: vec![
                    [0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.05 * len as f32, -0.1 * len as f32, 1.0],
                ],
            }),
            ..Default::default()
        };
        let mut set = BacSet::with_chara(bac);
        let mut clips = vec![None; 31];
        clips[30] = Some(clip);
        set.chara_anims = Some(AnimBank { clips });
        let mut a = MobAction::new(Arc::new(set));
        assert!(a.start_action(30));
        let mut total = Vec3::ZERO;
        while !a.is_finished() {
            a.advance();
            let d = a.root_motion();
            assert_eq!(d.x, 0.0);
            assert_eq!(d.y, 0.0);
            total += d;
        }
        assert!((total.z + 0.1 * len as f32).abs() < 1e-3, "total {total}");
    }

    #[test]
    fn a_state_sees_the_end_of_a_clip_a_tick_after_it() {
        let mut a = MobAction::new(Arc::new(crate::scenario::demo_bac_set()));
        assert!(a.start_action(20));
        while !a.is_current_anim_finished() {
            a.end_commands();
            a.advance();
        }
        assert_eq!(a.frame(), a.end_frame + 0x1_0000);
    }

    #[test]
    fn a_clip_is_held_by_its_root_until_it_has_blended_in() {
        use crate::scenario::{DEMO_ACTION_LENGTH, demo_bac};
        use toki_formats::bac::BacTypeItems;
        // The root starts 0.65 down and sinks 0.01 per frame.
        let len = DEMO_ACTION_LENGTH as u32;
        let clip = ClipMotion {
            frame_count: len + 1,
            base: Some(KeyframeTrack {
                frames: vec![0, len],
                values: vec![
                    [0.0, -0.65, 0.0, 1.0],
                    [0.0, -0.65 - 0.01 * len as f32, 0.0, 1.0],
                ],
            }),
            ..Default::default()
        };
        let action = |flags: u32| {
            let mut bac = demo_bac();
            for t in &mut bac.entries[30].types {
                if let BacTypeItems::Animation(anims) = t {
                    anims[0].flags = flags;
                    (anims[0].blend_weight, anims[0].blend_time) = (0.0, 0.25);
                }
            }
            let mut set = BacSet::with_chara(bac);
            let mut clips = vec![None; 31];
            clips[30] = Some(clip.clone());
            set.chara_anims = Some(AnimBank { clips });
            let mut a = MobAction::new(Arc::new(set));
            assert!(a.start_action(30));
            a
        };
        let near = |a: &MobAction, y: f32| (a.root_shift().y - y).abs() < 1e-4;

        let mut a = action(0);
        assert_eq!(a.blend_weight(), 0.25);
        assert!(near(&a, 0.65), "{}", a.root_shift());
        a.advance();
        a.advance();
        assert_eq!(a.blend_weight(), 0.75);
        assert!(near(&a, 0.67), "{}", a.root_shift());
        // Blended in on frame 3; from there the clip's own travel shows.
        a.advance();
        assert_eq!(a.blend_weight(), 1.0);
        a.advance();
        assert!(near(&a, 0.68), "{}", a.root_shift());

        // With root motion on another axis, the hold ends with the blend.
        let mut a = action(anim_flags::MOVE_Z);
        for _ in 0..4 {
            a.advance();
        }
        assert_eq!(a.root_shift(), Vec3::ZERO);
        let drawn = |a: &MobAction| anim_flags::pinned_axes(a.current_clip().unwrap().3);
        assert_eq!(drawn(&a), 0b100);

        // In the air it moves the fighter up and down as well, so that the
        // pose doesn't drop by where the root is. Only if it began there.
        for (starts, later, moves) in [
            (true, true, true),
            (true, false, true),
            (false, true, false),
        ] {
            let mut a = action(anim_flags::MOVE_Z);
            a.set_in_air(starts);
            assert!(a.start_action(30));
            a.set_in_air(later);
            a.advance();
            a.advance();
            let y = if moves { -0.01 } else { 0.0 };
            assert!((a.root_motion().y - y).abs() < 1e-5);
            assert_eq!(drawn(&a), if moves { 0b110 } else { 0b100 });
        }
        // Clips that move nobody stay as they are.
        let mut a = action(0);
        a.set_in_air(true);
        assert!(a.start_action(30));
        a.advance();
        assert_eq!((a.root_motion(), drawn(&a)), (Vec3::ZERO, 0));

        // Step vanishes keep the height, in the air too, and are held by
        // the root like any other clip.
        let mut a = action(anim_flags::MOVE_Z | anim_flags::KEEP_HEIGHT);
        a.set_in_air(true);
        assert!(a.start_action(30));
        assert!(near(&a, 0.65), "{}", a.root_shift());
        a.advance();
        a.advance();
        assert_eq!((a.root_motion().y, drawn(&a)), (0.0, 0b100));
        // One held by the pelvis moves nobody at all.
        let mut a = action(anim_flags::MOVE_MASK | anim_flags::HOLD_PELVIS);
        a.advance();
        a.advance();
        assert_eq!((a.root_motion(), drawn(&a)), (Vec3::ZERO, 0));
    }

    #[test]
    fn letting_go_ends_a_hold_loop_at_once_or_plays_it_out() {
        // The loop runs from frame 4 to 14.
        let after_release = |func_type| {
            let mut bac = crate::scenario::demo_bac();
            bac.entries[20]
                .types
                .push(BacTypeItems::Function(vec![BacFunction {
                    hdr: hdr(4, 10),
                    func_type,
                    unk0a: 0,
                    params: [0.0; 5],
                }]));
            let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
            a.start_action(20);
            for _ in 0..27 {
                a.advance();
                assert!(a.frame <= 14 * F);
            }
            assert_eq!(a.frame, 7 * F, "third time round");
            a.end_hold_loop();
            a.advance();
            (a.prev_frame, a.frame)
        };
        assert_eq!(after_release(functions::HOLD_LOOP), (7 * F, 8 * F));
        // What starts at the loop's last frame or its end is still run.
        assert_eq!(after_release(functions::HOLD_LOOP_SKIP), (12 * F, 15 * F));
    }

    #[test]
    fn fast_actions_do_not_skip_the_blast_on_rocks() {
        for speed in [1.0, 1.2, 1.5, 2.0] {
            for start in 2..8 {
                let mut bac = crate::scenario::demo_bac();
                let types = &mut bac.entries[20].types;
                types.push(BacTypeItems::Function(vec![BacFunction {
                    hdr: hdr(start, 1),
                    func_type: functions::BLOW_ROCKS,
                    unk0a: 0,
                    params: [0.0; 5],
                }]));
                types.push(BacTypeItems::TimeScale(vec![
                    toki_formats::bac::BacTimeScale {
                        hdr: hdr(0, 40),
                        time_scale: speed,
                    },
                ]));
                let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
                a.start_action(20);
                let blasts = (0..8).filter(|_| {
                    a.advance();
                    a.blows_rocks()
                });
                assert_eq!(blasts.count(), 1, "frame {start} at speed {speed}");
            }
        }
    }

    #[test]
    fn hide_functions_and_side_layers() {
        let mut bac = crate::scenario::demo_bac();
        let types = &mut bac.entries[20].types;
        types.push(BacTypeItems::Function(vec![BacFunction {
            hdr: hdr(2, 3),
            func_type: 6,
            unk0a: 0,
            params: [0.0; 5],
        }]));
        let BacTypeItems::Animation(anims) = &mut types[0] else {
            unreachable!()
        };
        // A tail animation that starts later must not replace the body's.
        let mut tail = anims[0];
        tail.hdr = hdr(1, 40);
        tail.ean_type = 11;
        anims.push(tail);
        let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
        a.start_action(20);
        let hidden: Vec<bool> = (0..8)
            .map(|_| {
                a.advance();
                assert_eq!(a.current_clip().unwrap().0, 5);
                a.is_hidden()
            })
            .collect();
        assert_eq!(hidden.iter().filter(|h| **h).count(), 3);
        assert!(!hidden[0] && !hidden[7]);
    }

    #[test]
    fn the_tail_layer_covers_clips_without_a_tail() {
        let run = |bank: i16, tails: Vec<BacAnimation>| {
            let mut bac = crate::scenario::demo_bac();
            let BacTypeItems::Animation(anims) = &mut bac.entries[20].types[0] else {
                unreachable!()
            };
            anims[0].ean_type = bank;
            anims.extend(tails);
            let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
            assert!(a.start_action(20));
            a
        };
        let item = |start: i16, clip: i16| BacAnimation {
            hdr: hdr(start, 1),
            ean_type: 9,
            ean_index: clip,
            flags: 0,
            frame_start: 7,
            frame_end: 10,
            frame_loop: 6,
            unk16: 0,
            speed: 1.0,
            blend_weight: 0.0,
            blend_time: 0.25,
        };

        // The character's own clips move the tail themselves.
        assert_eq!(run(CHARA_BANK, vec![]).tail_pose(), None);

        // Every action starts with clip 0 at full weight.
        let mut a = run(0, vec![item(2, 3)]);
        let whole = |frame| LayerPose {
            clip: (0, frame),
            weight: 1.0,
            from: None,
        };
        assert_eq!(a.tail_pose(), Some(whole(0.0)));
        a.advance();
        assert_eq!(a.tail_pose(), Some(whole(1.0)));
        // Its items blend others in, which loop on their own clock.
        let mut seen = Vec::new();
        for _ in 0..5 {
            a.advance();
            let t = a.tail_pose().unwrap();
            assert_eq!((t.clip.0, t.from), (3, Some((0, 1.0))));
            seen.push((t.clip.1, t.weight));
        }
        let expected = [(7.0, 0.25), (8.0, 0.5), (9.0, 0.75), (6.0, 1.0), (7.0, 1.0)];
        assert_eq!(seen, expected);

        // The next action's clip 0 is back at once.
        assert!(a.start_action(20));
        assert_eq!(a.tail_pose(), Some(whole(0.0)));
    }

    fn face_item(start: i16, duration: i16, clip: i16) -> BacAnimation {
        BacAnimation {
            hdr: hdr(start, duration),
            ean_type: 10,
            ean_index: clip,
            flags: 0,
            frame_start: 0,
            frame_end: -1,
            frame_loop: -1,
            unk16: 0,
            speed: 1.0,
            blend_weight: 0.0,
            blend_time: 0.5,
        }
    }

    /// An action that plays a clip of `bank` with these faces.
    fn with_faces(bank: i16, faces: Vec<BacAnimation>, own_anims: bool) -> MobAction {
        let mut bac = crate::scenario::demo_bac();
        let BacTypeItems::Animation(anims) = &mut bac.entries[20].types[0] else {
            unreachable!()
        };
        anims[0].ean_type = bank;
        anims.extend(faces);
        let mut set = BacSet::with_chara(bac);
        set.skill_info[0] = Some(SkillInfo {
            name: String::new(),
            is_ki_blast: false,
            has_hold_effect: false,
            own_anims,
            ..Default::default()
        });
        let mut a = MobAction::new(Arc::new(set));
        assert!(a.start_action(20));
        a
    }

    #[test]
    fn shared_clips_raise_the_body_by_its_size() {
        use toki_formats::esk::{Bone, Esk};
        let bone = |name: &str, parent, y| Bone {
            name: name.to_owned(),
            parent,
            child: None,
            sibling: None,
            relative: BoneTransform {
                position: [0.0, y, 0.0, 1.0],
                ..Default::default()
            },
            inv_bind: None,
        };
        let esk = Esk {
            bones: vec![
                bone("b_C_Base", None, 0.5),
                bone("b_C_Pelvis", Some(0), 0.8),
            ],
            ..Default::default()
        };
        // Action 20 plays a clip of `bank`, action 21 one of the character's.
        let action = |bank, own_anims| {
            let mut set = (**with_faces(bank, Vec::new(), own_anims).bac()).clone();
            let bac = set.slots[slot::CHARA].as_mut().unwrap();
            let mut entry = bac.entries[20].clone();
            for (entry, bank) in [(&mut bac.entries[20], bank), (&mut entry, CHARA_BANK)] {
                let BacTypeItems::Animation(anims) = &mut entry.types[0] else {
                    unreachable!()
                };
                (
                    anims[0].ean_type,
                    anims[0].blend_weight,
                    anims[0].blend_time,
                ) = (bank, 0.0, 0.25);
            }
            bac.entries[21] = entry;
            set.rig = Some(Rig::from_esk(&esk));
            let mut a = MobAction::new(Arc::new(set));
            assert!(a.start_action(20));
            a
        };
        let after = |a: &mut MobAction, ticks| {
            for _ in 0..ticks {
                a.advance();
            }
            a.pelvis_height()
        };
        for bank in [0, SKILL_BANK0] {
            let mut a = action(bank, false);
            assert!((a.pelvis_height() - 0.2).abs() < 1e-5);
            assert!((after(&mut a, 1) - 0.4).abs() < 1e-5);
            assert!((after(&mut a, 3) - 0.8).abs() < 1e-5);
            // The next clip takes over from there.
            assert!(a.start_action(21));
            assert!((a.pelvis_height() - 0.6).abs() < 1e-5);
            assert!(after(&mut a, 4).abs() < 1e-5);
        }
        // Clips that were made for the character.
        assert_eq!(after(&mut action(SKILL_BANK0, true), 5), 0.0);
        assert_eq!(after(&mut action(CHARA_BANK, false), 5), 0.0);

        let mut w = crate::BattleWorld::new_training_arena();
        let f = &mut w.fighters[0];
        f.mob_action = action(0, false);
        after(&mut f.mob_action, 5);
        let pelvis = |f: &crate::Fighter| f.slot_world(SLOT_PELVIS).0.y - f.feet().y;
        assert!((pelvis(f) - 1.3).abs() < 1e-5);
        f.reach = 1.25;
        assert!((f.raise() - 0.2).abs() < 1e-5 && (pelvis(f) - 1.5).abs() < 1e-5);
        f.reach = 0.75;
        assert!((f.raise() + 0.2).abs() < 1e-5 && (pelvis(f) - 1.1).abs() < 1e-5);
    }

    #[test]
    fn faces_blend_in_and_relax_when_their_item_ends() {
        let mut a = with_faces(CHARA_BANK, vec![face_item(2, 3, 14)], false);
        let mut seen = Vec::new();
        for _ in 0..8 {
            let face = a.face_poses()[0].unwrap();
            seen.push((face.clip.0, face.weight, face.from.map(|f| f.0)));
            // Nothing moves the forehead, so that stays as it is.
            assert_eq!(a.face_poses()[1].unwrap().clip.0, 0);
            a.advance();
        }
        let calm = (0, 1.0, None);
        let expected = [
            calm,
            calm,
            (14, 0.5, Some(0)),
            (14, 1.0, Some(0)),
            (14, 1.0, Some(0)),
            (0, 0.2, Some(14)),
            (0, 0.4, Some(14)),
            (0, 0.6, Some(14)),
        ];
        assert_eq!(seen, expected);

        // One that starts with the action blends from the last action's face.
        let mut a = with_faces(CHARA_BANK, vec![face_item(0, 9, 14)], false);
        a.advance();
        assert!(a.start_action(20));
        for weight in [0.5, 1.0] {
            let face = a.face_poses()[0].unwrap();
            assert_eq!((face.weight, face.from), (weight, Some((14, 1.0))));
            a.advance();
        }
    }

    #[test]
    fn faces_yield_to_the_characters_own_skill_animations() {
        let shows = |bank, flags, own| {
            let face = BacAnimation {
                flags,
                ..face_item(0, 9, 14)
            };
            with_faces(bank, vec![face], own).face_poses()[0].is_some()
        };
        assert!(!shows(12, 0, true));
        assert!(shows(12, OVER_OWN, true));
        assert!(shows(12, 0, false));
        assert!(shows(CHARA_BANK, 0, true));
        // The face that every action starts with gives way too.
        let rests = |own| with_faces(12, Vec::new(), own).face_poses()[0].is_none();
        assert!(rests(true) && !rests(false));
        assert!(!shows(CHARA_BANK, STOP_LAYER, false));
    }

    #[test]
    fn eyes_turn_and_go_back_when_the_time_is_up() {
        let mut bac = crate::scenario::demo_bac();
        bac.entries[20]
            .types
            .push(BacTypeItems::EyeMovement(vec![BacEyeMovement {
                hdr: hdr(0, 1),
                face_type: 0,
                flags: 0,
                arg0c: 4,
                arg0e: 6,
                arg10: 2,
                arg14: 4,
                arg18: 1.0,
                arg1c: 1.0,
            }]));
        let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
        assert!(a.start_action(20));
        assert_eq!(a.gaze(), Some([[0.0; 2]; 2]));
        a.advance();
        let half = a.gaze().unwrap();
        assert!((half[0][0] + 0.075).abs() < 1e-6 && (half[1][1] - 0.04).abs() < 1e-6);
        a.advance();
        assert_eq!(a.gaze(), Some([[-0.15, 0.07], [-0.04, 0.08]]));
        a.advance();
        a.advance();
        assert_eq!(a.gaze(), None);
    }

    #[test]
    fn colour_tables_change_with_their_items_and_stay_until_the_action_ends() {
        let colors = |main, blend, ratio| ToonColors { main, blend, ratio };
        let item = |start, frames, a, b| toki_formats::bac::BacToonColors {
            hdr: hdr(start, frames),
            start: a,
            end: b,
        };
        let mut bac = crate::scenario::demo_bac();
        bac.entries[20].types.push(BacTypeItems::ToonColors(vec![
            item(1, 1, colors(2, 0, 0.0), colors(2, 0, 0.0)),
            item(2, 4, colors(0, 1, 0.0), colors(0, 1, 1.0)),
        ]));
        let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
        assert!(a.start_action(20));
        let mut seen = Vec::new();
        for _ in 0..8 {
            seen.push(a.toon_table());
            a.advance();
        }
        let expected = [
            None,
            Some(2),
            Some(0),
            Some(0),
            Some(1),
            Some(1),
            Some(1),
            Some(1),
        ];
        assert_eq!(seen, expected);
        assert!(a.start_action(20));
        assert_eq!(a.toon_table(), None);
    }

    /// Broly (DB Super) has negative ones only.
    #[test]
    fn a_negative_time_scale_stops_at_its_end() {
        let frames = |time_scale: f32| {
            let mut bac = crate::scenario::demo_bac();
            let hdr = BacItemHeader {
                start_time: 3,
                duration: 3,
                unk04: 0,
                cond_flags: 0,
            };
            let item = toki_formats::bac::BacTimeScale { hdr, time_scale };
            bac.entries[20]
                .types
                .push(BacTypeItems::TimeScale(vec![item]));
            let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
            assert!(a.start_action(20));
            std::array::from_fn::<_, 6, _>(|_| {
                a.advance();
                a.frame() >> 16
            })
        };
        assert_eq!(frames(2.0), [1, 2, 3, 5, 7, 8]);
        assert_eq!(frames(-2.0), [1, 2, 3, 5, 6, 7]);
        assert_eq!(frames(-0.5), frames(0.5));
    }

    /// Past frame 256 an `f32` no longer holds every 16.16 frame. Ultimate 1410
    /// has an item there: after some slow motion, the rest of the way to its
    /// end could be lost to rounding.
    #[test]
    fn a_negative_time_scale_never_stops_an_action_late_in_it() {
        for start in [40, 256, 300] {
            for (before, time_scale, speed) in [
                (0.83, -0.16, 1.0),
                (0.9, -0.16, 1.0),
                (1.1, -0.5, 1.0),
                (0.7, -1.3, 1.0),
                (1.2, -0.7, 0.3),
                (0.9, -0.7, 0.9),
            ] {
                let mut bac = crate::scenario::demo_bac();
                let hdr = |start_time, duration| BacItemHeader {
                    start_time,
                    duration,
                    unk04: 0,
                    cond_flags: 0,
                };
                let scale = |hdr, time_scale| toki_formats::bac::BacTimeScale { hdr, time_scale };
                let entry = &mut bac.entries[20];
                if let BacTypeItems::Animation(anims) = &mut entry.types[0] {
                    anims[0].frame_start = 0;
                    anims[0].frame_end = 400;
                }
                entry.types.push(BacTypeItems::TimeScale(vec![
                    // Leaves the frame at a fraction.
                    scale(hdr(1, 7), before),
                    scale(hdr(start, 4), time_scale),
                ]));
                let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
                assert!(a.start_action(20));
                let mut last = -1;
                while a.frame() >> 16 < i32::from(start) + 10 {
                    a.advance_by(speed);
                    assert!(
                        a.frame() > last,
                        "stands still at {} ({before}, {time_scale}, {speed})",
                        a.frame() as f64 / 65536.0
                    );
                    last = a.frame();
                }
            }
        }
    }

    #[test]
    fn keep_frame_flag_continues_animation_from_current_frame() {
        // Models stamina-break hit-confirm transition (e.g. GOK 460 -> 462 and 461 -> 463),
        // where the follow-through BAC plays the same clip with `PLAY_FLAG_KEEP_FRAME` (0x200).
        let mut bac = crate::scenario::demo_bac();
        if let BacTypeItems::Animation(anims) = &mut bac.entries[20].types[0] {
            anims[0].frame_start = 0;
            anims[0].frame_end = 30;
            anims[0].flags = anim_flags::MOVE_Z;
        }
        if let BacTypeItems::Animation(anims) = &mut bac.entries[21].types[0] {
            anims[0].frame_start = 0;
            anims[0].frame_end = 30;
            anims[0].flags = anim_flags::MOVE_Z | anim_flags::KEEP_FRAME;
        }
        let mut a = MobAction::new(Arc::new(BacSet::with_chara(bac)));
        assert!(a.start_action(20));
        for _ in 0..9 {
            a.advance();
        }
        let frame_before = a.frame();
        assert_eq!(frame_before >> 16, 9);

        // Transition to the KEEP_FRAME follow-up: must continue at frame 9 instead of restarting at 0.
        assert!(a.start_action(21));
        assert_eq!(a.frame(), frame_before);
        a.advance();
        assert_eq!(a.frame() >> 16, 10);
    }
}
