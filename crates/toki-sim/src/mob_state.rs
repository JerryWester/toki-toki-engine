//! The movement half of `Mob`'s state machine: `MobStateShareBase` and the
//! `MobShareState*` states that move a fighter around (decomp
//! `src/DBXV2/Game/Battle/MobStateShareBase.cpp` and `MobShareState*.cpp`).
//!
//! Each state picks actions of the character's `_PLAYER.bac` ([`cmn`]); the
//! actions move the body through their BAC movement items and their
//! animations' root motion ([`crate::mob_move`]). The states themselves only
//! add the few velocities the game sets in code (`Mob +0x1a90`, per frame),
//! choose facing, and decide the next state.
//!
//! Ported: `CheckMovementTransition`, `CheckCancelTransition`,
//! `CheckMovementOrIdle`, the `CanEnter*` checks and the states Fw and
//! ShootingFw (idle),
//! Run, Jump, Rise, Fall, BoostDash (with its tap-to-step), Guard and Skill
//! (an action a BCM command started). Step vanish, burst dash and reverse
//! burst dash are not states of their own: they are BCM entries that need a
//! step or an attack (`activator_state_allows`), and their actions warp or
//! home in on the target by themselves.
//!
//! A fighter idles in ShootingFw once it is ready to shoot (`Mob +0x64 & 1`,
//! from the fifth frame on), and passes through Fw only on the way there.
//!
//! Not modeled: guard deflects, guard dash and guard run (only the running
//! transformation of kind 11 has them), suite height, Limit Burst,
//! transformations, giant and replay modes.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6};

use glam::Vec3;
use toki_formats::bdm::{damage_type, hit_flags};

use crate::chara_collision::DEFAULT_PHYS_MASS;
use crate::checksum::{Checksum, StateHasher};
use crate::command::{CommandResult, dir};
use crate::damage::{
    JUST_GUARD_INVINCIBLE_FRAMES, JUST_GUARD_KI_BONUS, adjust_damage_reaction_flags,
};
use crate::dual;
use crate::fighter::{Fighter, stamina_cost};
use crate::forms::FormContext;
use crate::grab::{end_state as grab_end, step_flags as grab_step};
use crate::input::buttons as btn;
use crate::mob_move::{TURN_RATE, pitch_of, rotate_y};
use crate::mob_stats::MobStats;
use crate::stage_mesh::GROUND_CONTACT;
use crate::status::{forbidden, free};
use crate::targeting::HELP_RANGE_SQUARED;
use crate::{FIGHTER_HALF_HEIGHT, TICK_RATE_HZ};

/// `MobStateId` values (`MobStateShareBase.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MobStateId {
    Fw = 0x01,
    Run = 0x02,
    Jump = 0x04,
    Rise = 0x05,
    Fall = 0x06,
    BoostDash = 0x08,
    Guard = 0x09,
    ShootingFw = 0x0d,
    Bound = 0x0e,
    Down = 0x0f,
    Wakeup = 0x10,
    DownRecovery = 0x11,
    Skill = 0x12,
    Damage = 0x13,
    DamageAir = 0x14,
    DamageGuard = 0x15,
    GuardBreak = 0x16,
    YorokeDamage = 0x17,
    /// Dodges a blow by itself ("Data Input").
    SwaySkill = 0x1a,
    /// Dodges a basic attack for stamina: Goku (Ultra Instinct), fighters with
    /// little health left, and created characters in Ultra Instinct.
    SwayGks = 0x1b,
    SwayFok = 0x1c,
    SwayAvater = 0x1d,
    FloatDown = 0x1f,
    BlowDown = 0x20,
    SpinDown = 0x21,
    WallDown = 0x22,
    KuzureDown = 0x23,
    SquashDown = 0x24,
    LargeShotDamage = 0x25,
    Stun = 0x26,
    /// Blinded, as by a Solar Flare (Taiyo-ken).
    Taiyou = 0x27,
    ShockDamage = 0x28,
    SleepDamage = 0x29,
    ParalysisDamage = 0x2a,
    StopDamage = 0x2b,
    TimeStopDamage = 0x2c,
    /// Plays the action that the hit names.
    CmnReaction = 0x2e,
    LockSkill = 0x33,
    LockSkillDamage = 0x34,
    Dead = 0x3d,
    Recovery = 0x3e,
    JustGuard = 0x3f,
    JustGuardDamage = 0x40,
    /// Two blows that hit at once: the clash.
    Dokabaki = 0x41,
    /// A DUAL ultimate ([`crate::dual`]): after the first blow, the one who
    /// struck it and the target that flies away.
    DualStarterWait = 0x46,
    DualStarterDamage = 0x47,
    /// Once an ally has joined, until the target is where the attack is.
    DualOwnerWait = 0x48,
    DualOwner = 0x49,
    DualPartnerWait = 0x4a,
    DualPartner = 0x4b,
    DualTargetFlight = 0x4c,
    DualTarget = 0x4d,
    /// Gets a fallen ally up at once, for a share of its own health.
    FlashRevive = 0x50,
}

impl MobStateId {
    pub fn name(self) -> &'static str {
        match self {
            MobStateId::Fw => "Fw",
            MobStateId::Run => "Run",
            MobStateId::Jump => "Jump",
            MobStateId::Rise => "Rise",
            MobStateId::Fall => "Fall",
            MobStateId::BoostDash => "BoostDash",
            MobStateId::Guard => "Guard",
            MobStateId::ShootingFw => "ShootingFw",
            MobStateId::Bound => "Bound",
            MobStateId::Down => "Down",
            MobStateId::Wakeup => "Wakeup",
            MobStateId::DownRecovery => "DownRecovery",
            MobStateId::Skill => "Skill",
            MobStateId::Damage => "Damage",
            MobStateId::DamageAir => "DamageAir",
            MobStateId::DamageGuard => "DamageGuard",
            MobStateId::GuardBreak => "GuardBreak",
            MobStateId::YorokeDamage => "YorokeDamage",
            MobStateId::SwaySkill => "SwaySkill",
            MobStateId::SwayGks => "SwayGks",
            MobStateId::SwayFok => "SwayFok",
            MobStateId::SwayAvater => "SwayAvater",
            MobStateId::FloatDown => "FloatDown",
            MobStateId::BlowDown => "BlowDown",
            MobStateId::SpinDown => "SpinDown",
            MobStateId::WallDown => "WallDown",
            MobStateId::KuzureDown => "KuzureDown",
            MobStateId::SquashDown => "SquashDown",
            MobStateId::LargeShotDamage => "LargeShotDamage",
            MobStateId::Stun => "Stun",
            MobStateId::Taiyou => "Taiyou",
            MobStateId::ShockDamage => "ShockDamage",
            MobStateId::SleepDamage => "SleepDamage",
            MobStateId::ParalysisDamage => "ParalysisDamage",
            MobStateId::StopDamage => "StopDamage",
            MobStateId::TimeStopDamage => "TimeStopDamage",
            MobStateId::CmnReaction => "CmnReaction",
            MobStateId::LockSkill => "LockSkill",
            MobStateId::LockSkillDamage => "LockSkillDamage",
            MobStateId::Dead => "Dead",
            MobStateId::Recovery => "Recovery",
            MobStateId::JustGuard => "JustGuard",
            MobStateId::JustGuardDamage => "JustGuardDamage",
            MobStateId::Dokabaki => "Dokabaki",
            MobStateId::DualStarterWait => "DualStarterWait",
            MobStateId::DualStarterDamage => "DualStarterDamage",
            MobStateId::DualOwnerWait => "DualOwnerWait",
            MobStateId::DualOwner => "DualOwner",
            MobStateId::DualPartnerWait => "DualPartnerWait",
            MobStateId::DualPartner => "DualPartner",
            MobStateId::DualTargetFlight => "DualTargetFlight",
            MobStateId::DualTarget => "DualTarget",
            MobStateId::FlashRevive => "FlashRevive",
        }
    }

    /// The states of `MobStateUtil::IsPlainMove` (0x140120d90): moving, guarding
    /// and lying there, but no attack and no blow that it reels from.
    pub(crate) fn is_plain_move(self) -> bool {
        matches!(
            self as i32,
            0x01 | 0x02 | 0x04..=0x09 | 0x0d..=0x11 | 0x16 | 0x19 | 0x1a | 0x20..=0x24
                | 0x26..=0x2a | 0x50
        )
    }

    /// Standing or hovering, free to do anything.
    pub fn is_idle(self) -> bool {
        matches!(self, Self::Fw | Self::ShootingFw)
    }

    /// `MobStateUtil::IsDamageState` (`MobStateUtil.cpp:1052`).
    /// Standing, moving or guarding, with everything open to the fighter.
    pub fn is_neutral(self) -> bool {
        use MobStateId::*;
        matches!(
            self,
            Fw | ShootingFw | Run | Jump | Rise | Fall | BoostDash | Guard
        )
    }

    pub fn is_damage_state(self) -> bool {
        matches!(
            self,
            Self::Bound
                | Self::Down
                | Self::Damage
                | Self::DamageAir
                | Self::GuardBreak
                | Self::YorokeDamage
                | Self::FloatDown
                | Self::BlowDown
                | Self::SpinDown
                | Self::WallDown
                | Self::KuzureDown
                | Self::SquashDown
                | Self::LargeShotDamage
                | Self::Stun
                | Self::Taiyou
                | Self::ShockDamage
                | Self::SleepDamage
                | Self::ParalysisDamage
                | Self::DualStarterDamage
                | Self::DualTargetFlight
                | Self::DualTarget
        )
    }

    /// Whether the fighter's effects end when this state follows `prev`
    /// (`Mob::SetupState`). A clash follows a damage state of the same tick.
    pub fn ends_effects(self, prev: Self) -> bool {
        let is_hurt = |s: Self| s.is_damage_state() || s == Self::LockSkillDamage;
        is_hurt(self) && !is_hurt(prev)
            || matches!(
                self,
                Self::Jump
                    | Self::Guard
                    | Self::DamageGuard
                    | Self::JustGuard
                    | Self::ShockDamage
                    | Self::SleepDamage
                    | Self::ParalysisDamage
                    | Self::StopDamage
                    | Self::TimeStopDamage
                    | Self::CmnReaction
                    | Self::Dokabaki
            )
    }

    /// `MobStateUtil::IsAirDamageState` (`MobStateUtil.cpp:1241`).
    pub fn is_air_damage_state(self) -> bool {
        matches!(
            self,
            Self::DamageAir | Self::FloatDown | Self::BlowDown | Self::SpinDown
        )
    }

    /// `!MobStateUtil::IsNotGuardState` (`MobStateUtil.cpp:1149`).
    pub fn is_guard_state(self) -> bool {
        matches!(self, Self::Guard | Self::DamageGuard | Self::GuardBreak)
    }

    /// `MobStateUtil::IsStaggerState` (`MobStateUtil.cpp:1228`).
    pub fn is_stagger_state(self) -> bool {
        matches!(
            self,
            Self::Damage
                | Self::GuardBreak
                | Self::YorokeDamage
                | Self::WallDown
                | Self::KuzureDown
                | Self::SquashDown
        )
    }

    /// `MobStateUtil::IsInLockSkill`: participating in a melee grab / throw.
    pub fn is_lock_skill(self) -> bool {
        matches!(self, Self::LockSkill | Self::LockSkillDamage)
    }
}

/// How long `Recovery` rests (`setting.stg` `+0x38`).
const REST_FRAMES: f32 = 180.0;

/// Action ids the share states play, entries of `_PLAYER.bac`.
pub mod cmn {
    pub const IDLE_GROUND: i32 = 0x00;
    pub const IDLE_AIR: i32 = 0x01;
    /// Free movement (`GetIdleBacId`, a misnomer): ground run / flight.
    pub const MOVE_GROUND: i32 = 0x02;
    pub const MOVE_AIR: i32 = 0x03;
    /// Locked-on flight relative to the target, by
    /// [`super::classify_relative_dir4`] class 1, 2 and 3 (class 0 is
    /// [`MOVE_AIR`]): back, right, left.
    pub const STRAFE: [i32; 3] = [0x04, 0x05, 0x06];
    pub const BOOST_START: i32 = 0x07;
    pub const BOOST_LOOP: i32 = 0x08;
    pub const BOOST_STOP: i32 = 0x09;
    /// Steps (ground, air): forward, back, right (local `+X`), left.
    pub const STEP_FWD: [i32; 2] = [0x0d, 0x0e];
    pub const STEP_BACK: [i32; 2] = [0x0f, 0x10];
    pub const STEP_SIDE3: [i32; 2] = [0x11, 0x12];
    pub const STEP_SIDE2: [i32; 2] = [0x13, 0x14];
    /// After a step-vanish flip ([`FLIPS`]), which has a boost start and
    /// steps of its own: forward, back, `STEP_SIDE3`, `STEP_SIDE2`.
    pub const FLIP_BOOST_START: i32 = 0x2c1;
    pub const FLIP_STEPS: [i32; 4] = [0x2c4, 0x2c7, 0x2ca, 0x2cd];
    pub const FLIPS: [i32; 4] = [0x2bc, 0x2c6, 0x2c9, 0x2cc];
    /// Idle in the air, looking up or down at the target.
    pub const HOVER_UP: i32 = 0xbe;
    pub const HOVER_DOWN: i32 = 0xbf;
    /// Dodging a blow from the front, the back and the two sides.
    pub const SWAY_SKILL: [[i32; 2]; 4] = [
        [0x2fd, 0x2fe],
        [0x2ff, 0x300],
        [0x2fe, 0x300],
        [0x2fd, 0x2ff],
    ];
    /// The same for the dodges that cost stamina.
    pub const SWAY: [[i32; 2]; 4] = [
        [0x302, 0x303],
        [0x304, 0x305],
        [0x303, 0x305],
        [0x302, 0x304],
    ];
    /// Standing over a fallen ally to help it up.
    pub const HELP_UP: i32 = 0xda;
    pub const FLASH_REVIVE: i32 = 0x2da;
    pub const RISE: i32 = 0x15;
    pub const FALL: i32 = 0x17;
    /// `g_actionTableNormal` (0x141487bd0): the jump actions, by
    /// [`super::jump`] offset.
    pub const JUMP: i32 = 0x18;
    /// Guard start, loop, end (ground, air).
    pub const GUARD_START: [i32; 2] = [0x36, 0x39];
    pub const GUARD_LOOP: [i32; 2] = [0x37, 0x3a];
    pub const GUARD_END: [i32; 2] = [0x38, 0x3b];
    /// Guard hitstun (light, medium, heavy; +1 for air).
    pub const DAMAGE_GUARD_LIGHT: i32 = 0x3c;
    pub const DAMAGE_GUARD_MED: i32 = 0x3e;
    pub const DAMAGE_GUARD_HEAVY: i32 = 0x40;
    /// Guard break (ground, air).
    pub const GUARD_BREAK: [i32; 2] = [0x42, 0x43];
    /// Back up after a revival: start, loop, end (ground, air).
    pub const REST_START: [i32; 2] = [0x44, 0x47];
    pub const REST_LOOP: [i32; 2] = [0x45, 0x48];
    pub const REST_END: [i32; 2] = [0x46, 0x49];
    /// Stun start, loop, end (ground, air).
    pub const STUN_START: [i32; 2] = [0x44, 0x47];
    pub const STUN_LOOP: [i32; 2] = [0x45, 0x48];
    pub const STUN_END: [i32; 2] = [0x46, 0x49];
    /// Spin-down tailspin (`MobShareStateSpinDown.cpp`).
    pub const SPIN_DOWN: i32 = 0xaa;
    /// Wall splat stick & fall (back, front).
    pub const WALL_STICK_BACK: i32 = 0xab;
    pub const WALL_FALL_BACK: i32 = 0xac;
    pub const WALL_STICK_FRONT: i32 = 0xad;
    pub const WALL_FALL_FRONT: i32 = 0xae;
    /// Down recovery / ukemi actions (`MobShareStateDownRecovery.cpp`).
    pub const RECOVER_STAND: i32 = 0x55;
    pub const RECOVER_FRONT: i32 = 0x56;
    pub const RECOVER_BACK: i32 = 0x57;
    pub const RECOVER_LEFT: i32 = 0x58;
    pub const RECOVER_RIGHT: i32 = 0x59;
    pub const RECOVER_BUTTON: i32 = 0x5a;
    pub const RECOVER_AIR: i32 = 0x5b;
    pub const RECOVER_AIR_FACE_DOWN: i32 = 0x5c;
    pub const RECOVER_BACK_HIGH: i32 = 0xc7;
    /// Collapse (`KuzureDown`, finite collapse into `Down`).
    pub const KUZURE_DOWN: i32 = 0xaf;
    /// What status effects play. Pairs are for the ground and the air.
    pub const BLINDED: [i32; 2] = [0xb0, 0xb1];
    pub const SHOCKED: i32 = 0xb3;
    pub const SQUASHED: i32 = 0xb4;
    pub const ASLEEP: [i32; 2] = [0xb5, 0xb6];
    pub const WAKE: i32 = 0x53;
    pub const PARALYZED: i32 = 0xb7;
    pub const PARALYZED_END: i32 = 0xb8;
    /// The common reaction that ends on the ground.
    pub const REACTION_FALL: i32 = 0xc2;
    pub const LARGE_SHOT: i32 = 0x126;
    /// The clash of two blows: one side's part, the other's, and how both
    /// spring apart.
    pub const CLASH_ALPHA: i32 = 0xd7;
    pub const CLASH_BETA: i32 = 0xd8;
    pub const CLASH_END: i32 = 0xd9;
}

/// The turn-around, an entry of `CMN.bac` (absolute id).
const TURN_AROUND: i32 = 0xcc;

/// The light attack that rushes in, in the character's own BAC.
pub(crate) const LIGHT_ATTACK: i32 = 0x1b3;

/// A body that still turns by more than this (radians) does not start a
/// turn-around. The game asks whether the facing was set since the last
/// frame (`Mob +0x5c & 4`).
const TURN_SETTLED: f32 = 0.01;

/// `MobShareStateRun::vf06` (0x140132130), 10 and 25 degrees.
const RUN_LEAN_AIR: f32 = 0.174_532_92;
const RUN_LEAN_GROUND: f32 = 0.436_332_32;
/// `MobShareStateBoostDash::vf06`, 45 degrees.
const BOOST_LEAN: f32 = FRAC_PI_4;
/// `MobShareStateRun::StartMotionBlend`: how fast the clip of another
/// direction blends in, per frame.
const RUN_TURN_BLEND: f32 = 0.05;

/// `g_mob_turn_min`: the smallest turn of a clip that turns the body.
pub(crate) const ROOT_TURN_MIN: f32 = 0.000_174_533;

/// Offsets into the jump action table (`GetActionTableId`): five phases each
/// for a jump on the spot, forward and backward.
mod jump {
    pub const FORWARD: i32 = 5;
    pub const BACK: i32 = 10;
    /// Crouch, on the ground.
    pub const START: i32 = 0;
    pub const UP: i32 = 1;
    pub const AIR: i32 = 2;
    /// Close to the ground; most characters have none.
    pub const PRE_LAND: i32 = 3;
    pub const LAND: i32 = 4;
}

/// `IsStickTilted(0.6f)`: `Command::vf29` compares against the squared
/// stick length.
const RUN_TILT: f32 = 0.6;
/// `MobShareStateRun::OnUpdate`'s keep-running threshold.
const RUN_KEEP_TILT: f32 = 0.55;
/// `MobShareStateRun::SelectMoveBac`'s minimum time between action changes.
const RUN_RESELECT_SECONDS: f32 = 0.133_333_34;
/// `MobShareStateRun::SelectMoveBac`: how long flight around the target or
/// free flight lasts at least before one turns into the other.
const RUN_MODE_SECONDS: f32 = 0.5;
/// `MobShareStateRun::UpdateVerticalMove`, per frame.
const VERTICAL_SPEED: f32 = 0.125;
/// `IsTargetWithinDistSq(-1)` / `IsTargetBeyondDistSq(-1)`: the distance
/// at which movement goes around the target instead of anywhere.
const LOCK_MOVE_RANGE: f32 = 5.0;
/// `MobCheckTransformReset(-1)`: lower than this, a jump starts from the
/// ground and a dash lands.
const LOW_ALTITUDE: f32 = 1.0;
/// `g_jumpMaxTurn141487dc0`: a jump within 30 degrees of the target goes
/// straight to it.
const JUMP_SNAP_COS: f32 = 0.866;
/// Fastest fall of a jump, per frame.
const JUMP_MAX_FALL: f32 = -0.2;
/// `g_fwMaxHoverPitch141487c80` and the thresholds after it: how far idle
/// in the air tilts to the target, when it starts to and with which action.
const HOVER_MAX_PITCH: f32 = 1.396_26;
const HOVER_TILT: f32 = 0.349_065_84;
const HOVER_TILT_SECONDS: f32 = 0.5;
/// `g_fwLandingSlopeThresh141487d78`: tilted more than this, touching the
/// ground plays the landing.
const LANDING_TILT: f32 = FRAC_PI_6;
/// `g_boostDashMaxPitch141487d08`.
const BOOST_MAX_PITCH: f32 = FRAC_PI_4;
/// `MobShareStateBoostDash::UpdatePitchInput`'s pitch step.
const BOOST_PITCH_STEP: f32 = 0.4;
/// `MobShareStateBoostDash::OnUpdate`: the stamina that the loop takes.
const BOOST_STAMINA_PER_FRAME: f32 = 0.16;
/// `MobShareStateBoostDash::OnEnter`: a dash away from a near target turns
/// after this many frames.
const BACK_DASH_TURN_FRAMES: u8 = 5;
/// `g_riseHoverAlt140f6e508`: `MobShareStateRise` keeps rising until the
/// body is this far off the ground (± 0.25) even if ascend is let go.
const RISE_HOVER_ALT: f32 = 1.0;

/// `Mob` vf58 (0x1400c6120, `Mob::IsBusy` in the decomp): whether a BCM
/// entry's `+0x1c` mask lets it start from mob state `state` playing share
/// action `action`. Any matching bit is enough; 0 allows every state.
/// Damage (0x10) and the bits from 0x2000 up are not modeled and never
/// match. The Idle bit also holds in an open movement cancel window, which
/// the caller checks.
pub(crate) fn activator_state_allows(bits: u32, state: i32, action: i32) -> bool {
    if bits == 0 {
        return true;
    }
    let boost = state == MobStateId::BoostDash as i32;
    let stepping = boost && ((0x0d..=0x14).contains(&action) || cmn::FLIP_STEPS.contains(&action));
    if bits & 0x1 != 0
        && (matches!(state, 1 | 2 | 0x0d) || (0x1a..=0x1e).contains(&state) || stepping)
    {
        return true;
    }
    if bits & 0x2 != 0 && (state == 0x12 || (0x19..=0x1e).contains(&state)) {
        return true;
    }
    if bits & 0x4 != 0 && boost && matches!(action, 0x08 | 0x0b | 0x1c7) {
        return true;
    }
    if bits & 0x8 != 0 && ((9..=0x0c).contains(&state) || state == 0x15) {
        return true;
    }
    // `0x10`: damage states (evasive skills & vanish out of hitstun/knockback).
    if bits & 0x10 != 0
        && matches!(
            state,
            0x0e | 0x0f | 0x13 | 0x14 | 0x16 | 0x17 | 0x1f..=0x23 | 0x25..=0x2a
        )
    {
        return true;
    }
    // Some of the reactions that a hit names.
    if bits & 0x10 != 0
        && state == MobStateId::CmnReaction as i32
        && matches!(action, 0xc0 | 0xc2 | 0xdb | 0x2f3..=0x2fa)
    {
        return true;
    }
    if bits & 0x80 != 0 && state == 0x15 {
        return true;
    }
    if bits & 0x1000 != 0 && (0x302..=0x305).contains(&action) {
        return true;
    }
    if state == MobStateId::Jump as i32 {
        let phase = action - cmn::JUMP;
        if (bits & 0x20 != 0 && matches!(phase, 1..=3))
            || (bits & 0x40 != 0 && matches!(phase, 6..=8 | 0xb..=0xd))
        {
            return true;
        }
    }
    if boost {
        let step_bit = match action {
            0x0e | 0x2c4 => 0x100,
            0x10 | 0x2c7 => 0x200,
            0x12 | 0x2ca => 0x400,
            0x14 | 0x2cd => 0x800,
            _ => 0,
        };
        if bits & step_bit != 0 {
            return true;
        }
    }
    false
}

/// The `Mob` facts [`activator_conditions_allow`] reads.
pub(crate) struct ActivatorContext {
    pub airborne: bool,
    /// `Mob::IsTouchingGround`.
    pub touches_ground: bool,
    /// From this fighter to its lock-on target.
    pub to_target: Option<Vec3>,
    /// The character's close range and touching range
    /// ([`crate::mob_action::MoveParams`]).
    pub near: f32,
    pub contact: f32,
    /// The entry has a loop node, which lifts the ground and air conditions.
    pub looping: bool,
    /// `Mob +0x54 & 0x10000`: current action landed an unblocked hit.
    pub hit_landed: bool,
    /// `Mob +0x54 & 0x20000`: current action was guarded/blocked.
    pub hit_guarded: bool,
    /// Target is currently in an airborne damage state (`Mob::vf57` bit `0x100000`).
    pub target_air_damage: bool,
    /// The share of its health that the target has left, if there is one.
    pub target_health: Option<f32>,
    /// The target's awoken skill is sealed (`Mob +0x68 & 0x20`).
    pub target_sealed: bool,
    /// The skill of the entry has been used in this battle.
    pub is_used: bool,
    /// Fighter is currently stamina-broken (`Mob::Func0CFFE0`, bit `0x2000000`).
    pub stamina_broken: bool,
    /// The skill's hits landed or were held off in this action (`Mob +0x1d40`).
    pub hit_by_skill: bool,
    /// One of the fighter's shots got as near as its file asks.
    pub shot_near: bool,
    /// The action has caught a shot.
    pub shot_caught: bool,
    /// A shot of the fighter met the ground during the action.
    pub shot_met_ground: bool,
    /// The armour of the action has caught a blow.
    pub blow_caught: bool,
    /// It has caught a hit of either kind, and is in a cancel window.
    pub can_answer: bool,
    /// The skill has shots under way.
    pub shot_live: bool,
    /// `Mob +0x64 & 1`.
    pub ki_blast_ready: bool,
    pub form: FormContext,
}

/// `Mob` vf57 (0x1400c4bf0), the condition part: every bit set in a BCM
/// entry's `+0x18` mask (XV2-Tools' `PrimaryActivatorConditions`) must
/// hold. Evaluates ground/air (`0x1`/`0x2`), feet on the ground (`0x4`/`0x40000`), attack hit/blocked (`0x8`/`0x10`),
/// target distance (`0x20`/`0x40`/`0x80000`), base vs transformed (`0x80`/`0x100`),
/// target airborne damage (`0x100000`), lock target (`0x400000`), and not
/// stamina-broken (`0x2000000`). Of counters: a hit (`0x1000`) or a blow
/// (`0x10000`) held off by the action's armour. Of projectiles: ki blasts ready (`0x200`), a
/// shot caught (`0x20000`), one that met the ground (`0x200000`), and shots of the
/// skill under way (`0x1000000`). Also a skill that works once only
/// (`0x10000000`), and a target with at most a quarter of its health
/// (`0x20000000`) or with its awoken skill sealed (`0x80000000`).
///
/// `0x40000000` narrows the hit conditions to hits of the skill of the entry.
pub(crate) fn activator_conditions_allow(bits: u32, ctx: &ActivatorContext) -> bool {
    const ALMOST_BEATEN: f32 = 0.25;
    if bits & 0x8000_0000 != 0 && !ctx.target_sealed {
        return false;
    }
    if bits & 0x1000_0000 != 0 && ctx.is_used {
        return false;
    }
    if bits & 0x2000_0000 != 0 && ctx.target_health.is_none_or(|h| h > ALMOST_BEATEN) {
        return false;
    }
    if bits & 0x1 != 0 && ctx.airborne && !ctx.looping {
        return false;
    }
    if bits & 0x2 != 0 && !ctx.airborne && !ctx.looping {
        return false;
    }
    if bits & 0x4_0004 != 0 && !ctx.touches_ground {
        return false;
    }
    // `Mob::vf57` lines 14079..14089: hit (`0x8`), guarded (`0x10`), or either (`0x18`).
    if bits & 0x18 == 0x18 {
        if !ctx.hit_landed && !ctx.hit_guarded && !ctx.shot_near {
            return false;
        }
    } else if bits & 0x8 != 0 {
        if !ctx.hit_landed && !ctx.shot_near {
            return false;
        }
    } else if bits & 0x10 != 0 && !ctx.hit_guarded {
        return false;
    }
    if bits & 0x4000_0000 != 0 && bits & 0x18 != 0 && !ctx.hit_by_skill {
        return false;
    }
    if (bits & 0x200 != 0 && !ctx.ki_blast_ready)
        || (bits & 0x1000 != 0 && !ctx.can_answer)
        || (bits & 0x10000 != 0 && !ctx.blow_caught)
        || (bits & 0x20000 != 0 && !ctx.shot_caught)
        || (bits & 0x200000 != 0 && !ctx.shot_met_ground)
        || (bits & 0x1000000 != 0 && !ctx.shot_live)
    {
        return false;
    }
    if bits & 0x100000 != 0 && !ctx.target_air_damage {
        return false;
    }
    if bits & 0x2000000 != 0 && ctx.stamina_broken {
        return false;
    }
    // Only while not transformed, or only while so; both together are ignored.
    match bits & 0x180 {
        0x80 if ctx.form.kind.is_some() => return false,
        0x100 if !ctx.form.allows_next() => return false,
        _ => {}
    }
    if bits & 0x400000 != 0 && ctx.to_target.is_none() {
        return false;
    }
    if bits & (0x20 | 0x40 | 0x80000) != 0 {
        let within = |range: f32| {
            ctx.to_target
                .is_some_and(|d| d.length_squared() <= range * range)
        };
        if (bits & 0x20 != 0 && !within(ctx.near))
            || (bits & 0x40 != 0 && within(ctx.near))
            || (bits & 0x80000 != 0 && !within(ctx.contact))
        {
            return false;
        }
    }
    true
}

/// `ClassifyRelativeDir4` (0x140278bd0, read from the exe): `dir` compared
/// with `reference` on the ground plane. 0: within 45° of it; 1: more than
/// 105° away; otherwise 3 if `(reference × dir).y >= 0`, else 2.
pub fn classify_relative_dir4(reference: Vec3, dir: Vec3) -> u8 {
    let a = Vec3::new(reference.x, 0.0, reference.z).normalize_or_zero();
    let b = Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
    let dot = a.dot(b);
    if dot > 0.707_106_77 {
        0
    } else if dot < -0.258_819_04 {
        1
    } else if a.z * b.x - a.x * b.z >= 0.0 {
        3
    } else {
        2
    }
}

/// A state that waits for the turn-around to end (`Mob +0x287c`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PendingState {
    Run,
    /// The command's action and the command itself.
    Skill(i32, CommandResult),
}

impl Checksum for PendingState {
    fn checksum(&self, h: &mut StateHasher) {
        match self {
            Self::Run => 1u8.checksum(h),
            Self::Skill(id, result) => {
                2u8.checksum(h);
                id.checksum(h);
                result.checksum(h);
            }
        }
    }
}

/// Changes to the game's rules that are not in the game, off by default.
/// Part of match setup, like the controls: online, both peers must agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Homebrew {
    /// Never play the turn-around animation before moving or attacking with
    /// the back to the target.
    pub no_turn_around: bool,
    /// In the air, keep facing the target and strafing at any distance,
    /// where the game switches to flying freely beyond [`LOCK_MOVE_RANGE`].
    pub keep_strafing: bool,
}

impl Homebrew {
    /// Reads the options from environment variables, through `get`: on if
    /// set to anything but nothing or `0`.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Self {
        let on = |name| get(name).is_some_and(|v| !v.is_empty() && v != "0");
        Self {
            no_turn_around: on("TOKI_NO_TURN_AROUND"),
            keep_strafing: on("TOKI_KEEP_STRAFING"),
        }
    }
}

impl Checksum for Homebrew {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            no_turn_around,
            keep_strafing,
        } = self;
        no_turn_around.checksum(h);
        keep_strafing.checksum(h);
    }
}

/// The state machine's own data (`Mob +0x15c0` and the state objects'
/// members). Plain values, so it snapshots with the fighter.
#[derive(Debug, Clone, PartialEq)]
pub struct MobShareState {
    pub id: MobStateId,
    /// `Mob +0x15c4`.
    pub prev_id: MobStateId,
    /// `Mob +0x2730`: how often the state changed, also to the same one.
    pub changes: u32,
    /// `m_stateTimer14`, seconds.
    pub timer: f32,
    /// `m_jumpHoldLatch24`.
    jump_hold_latch: bool,
    /// Fw `m_pendingEndBac2c`.
    pending_end_bac: i32,
    /// Run `m_rising30` / `m_falling34`.
    rising: bool,
    falling: bool,
    /// Run `m_freeRun2c`: not bound to the target.
    free_run: bool,
    /// Run `m_sinceTurn48`, seconds.
    since_turn: f32,
    /// The dodge took the last of the stamina.
    pub(crate) sway_exhausts: bool,
    /// Fw `m_hoverTiltTimer28`, seconds.
    hover_timer: f32,
    /// BoostDash `m_dashDir30`.
    dash_dir: Vec3,
    /// BoostDash `m_entryBacId2c`.
    entry_action: i32,
    /// BoostDash `m_backDashTimer48`, frames, while `m_backDashTurn40`.
    back_dash_timer: Option<u8>,
    /// BoostDash `m_descend44`.
    dash_descend: bool,
    dash_ascend: bool,
    /// Jump `m_heldTime38`.
    held_time: f32,
    jump: JumpMotion,
    /// The attack or skill began out of a jump (`Mob +0x1880`).
    from_jump: bool,
    /// Grab follow-up actions `(attacker_action, victim_action)` from the
    /// active BCM entry's `aux_22[2..=3]` (absolute BAC action ids).
    pub(crate) skill_grab_actions: Option<(i32, i32)>,
}

/// A jump's own movement (`Mob +0x1a90` and `MobShareStateJump`'s members),
/// which an attack started in the air carries on with.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct JumpMotion {
    active: bool,
    /// Seconds since lift-off.
    time: f32,
    velocity: Vec3,
    gravity: f32,
    /// `m_fromAir2c`: started in the air, and ends at the same height.
    from_air: bool,
    start_y: f32,
    /// First action of the jump's table row ([`jump`]).
    table: i32,
}

impl JumpMotion {
    /// `MobStateShareBase::GetJumpVelocity` (0x14011c250), per frame.
    fn velocity(&self) -> Vec3 {
        let mut v = self.velocity;
        v.y = (v.y + self.gravity * (self.time * TICK_RATE_HZ)).max(JUMP_MAX_FALL);
        v
    }
}

impl MobShareState {
    /// Flying up or down by the player's input (`Mob +0x70 & 0x600`).
    pub(crate) fn is_ascending(&self) -> bool {
        match self.id {
            MobStateId::Run => self.rising,
            MobStateId::BoostDash => self.dash_ascend,
            id => id == MobStateId::Rise,
        }
    }

    pub(crate) fn is_descending(&self) -> bool {
        match self.id {
            MobStateId::Run => self.falling,
            MobStateId::BoostDash => self.dash_descend,
            id => id == MobStateId::Fall,
        }
    }
}

impl Default for MobShareState {
    fn default() -> Self {
        Self {
            id: MobStateId::Fw,
            prev_id: MobStateId::Fw,
            changes: 0,
            timer: 0.0,
            jump_hold_latch: false,
            pending_end_bac: -1,
            rising: false,
            falling: false,
            free_run: false,
            since_turn: 0.0,
            sway_exhausts: false,
            hover_timer: 0.0,
            dash_dir: Vec3::ZERO,
            entry_action: -1,
            back_dash_timer: None,
            dash_descend: false,
            dash_ascend: false,
            held_time: 0.0,
            jump: JumpMotion::default(),
            from_jump: false,
            skill_grab_actions: None,
        }
    }
}

impl Checksum for MobStateId {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for JumpMotion {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            active,
            time,
            velocity,
            gravity,
            from_air,
            start_y,
            table,
        } = self;
        active.checksum(h);
        time.checksum(h);
        velocity.checksum(h);
        gravity.checksum(h);
        from_air.checksum(h);
        start_y.checksum(h);
        table.checksum(h);
    }
}

impl Checksum for MobShareState {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            prev_id,
            changes,
            timer,
            jump_hold_latch,
            pending_end_bac,
            rising,
            falling,
            free_run,
            since_turn,
            sway_exhausts,
            hover_timer,
            dash_dir,
            entry_action,
            back_dash_timer,
            dash_descend,
            dash_ascend,
            held_time,
            jump,
            from_jump,
            skill_grab_actions,
        } = self;
        id.checksum(h);
        prev_id.checksum(h);
        changes.checksum(h);
        timer.checksum(h);
        jump_hold_latch.checksum(h);
        pending_end_bac.checksum(h);
        rising.checksum(h);
        falling.checksum(h);
        free_run.checksum(h);
        since_turn.checksum(h);
        sway_exhausts.checksum(h);
        hover_timer.checksum(h);
        dash_dir.checksum(h);
        entry_action.checksum(h);
        back_dash_timer.checksum(h);
        dash_descend.checksum(h);
        dash_ascend.checksum(h);
        held_time.checksum(h);
        jump.checksum(h);
        from_jump.checksum(h);
        skill_grab_actions.is_some().checksum(h);
        if let Some((a, v)) = skill_grab_actions {
            a.checksum(h);
            v.checksum(h);
        }
    }
}

/// Which of a (ground, air) pair applies.
pub(crate) fn pick(pair: [i32; 2], airborne: bool) -> i32 {
    pair[airborne as usize]
}

impl Fighter {
    // ------------------------------------------------------------------
    // Mob helpers
    // ------------------------------------------------------------------

    /// `MobPlayAction` (0x1400c3be0).
    /// Share-state ids are relative to the character's `_PLAYER.bac`
    /// (`BacSet::share_base`), where the game keeps its movement actions.
    pub(crate) fn play(&mut self, action_id: i32) {
        let base = self.mob_action.bac().share_base;
        self.start_action(action_id + base);
        // `PreviewMovementAtOffset`
        self.preview_move = matches!(
            self.state.id,
            MobStateId::Run | MobStateId::Rise | MobStateId::Fall | MobStateId::BoostDash
        );
    }

    /// `MobPlayAction` (0x1400c3be0) with an absolute action id. Whatever
    /// the last action did to the body ends here, and its hitboxes may hit
    /// everyone again.
    pub(crate) fn start_action(&mut self, action_id: i32) {
        self.shooting.start_action();
        self.aim.start_action();
        self.damage.hit_landed = false;
        self.damage.hit_guarded = false;
        self.damage.hit_held_off = false;
        self.damage.blow_caught = false;
        self.damage.cancel_locked = false;
        self.damage.shot_just_guarded = false;
        self.phys_mass = DEFAULT_PHYS_MASS;
        self.end_taunt_move();
        self.path = None;
        self.preview_move = false;
        self.strafing = false;
        self.level = false;
        if self.air_lock {
            self.air_lock = false;
            self.airborne = true;
        }
        if self.state.prev_id != MobStateId::BoostDash {
            self.snap_turn();
        }
        if !self.airborne {
            self.pitch_to = 0.0;
            self.lean = 0.0;
        }
        self.max_lean = self.state_max_lean();
        let turned = self.turn_to_root() | std::mem::take(&mut self.turned_early);
        self.mob_action.set_in_air(self.in_air());
        self.mob_action.start_action(action_id);
        if turned {
            self.mob_action.skip_blend();
        }
        self.note_skill_use();
    }

    /// `MobRecordSkillUsage` (0x1400d26b0), the part that commands ask about.
    fn note_skill_use(&mut self) {
        if self.mob_action.is_borrowing_bac() {
            return;
        }
        let slot = self.mob_action.active_skill_slot();
        let info = usize::try_from(slot).ok();
        let info = info.and_then(|i| self.mob_action.bac().skill_info.get(i)?.as_ref());
        if let Some(info) = info
            && !self.used_skills.contains(&(slot, info.number))
        {
            self.used_skills.push((slot, info.number));
        }
    }

    /// `MobStateShareBase::vf06`: how far the body leans into a turn.
    fn state_max_lean(&self) -> f32 {
        match self.state.id {
            MobStateId::Run if self.in_air() => RUN_LEAN_AIR,
            MobStateId::Run => RUN_LEAN_GROUND,
            MobStateId::BoostDash => BOOST_LEAN,
            _ => 0.0,
        }
    }

    /// `Mob::TurnToRoot` (0x1400c30d0): the body takes over the way the
    /// last action's clip left it facing. An action replaced in the tick it
    /// started was never posed: the turn before it still counts.
    /// Whether there was a turn to take over.
    fn turn_to_root(&mut self) -> bool {
        if !self.mob_action.is_posed() {
            return false;
        }
        self.root_turn = 0.0;
        let yaw = self.mob_action.root_yaw();
        let turned = yaw.abs() > ROOT_TURN_MIN;
        if turned {
            self.facing = rotate_y(self.facing, yaw).normalize_or(self.facing);
            self.root_turn = yaw;
        }
        turned
    }

    /// Plays the actions of another fighter from now on, or its own again. The
    /// turn of the clip so far counts first, as the new files don't know it.
    pub(crate) fn borrow_bac(&mut self, bac: Option<std::sync::Arc<crate::BacSet>>) {
        self.turned_early = self.turn_to_root();
        self.mob_action.set_borrowed_bac(bac);
    }

    // ------------------------------------------------------------------
    // Charged attacks
    // ------------------------------------------------------------------

    /// Lets an action out of its hold loop once the
    /// button is up, or the command's own condition ends it.
    pub(crate) fn update_hold_loop(&mut self) {
        if self.state.id != MobStateId::Skill {
            return;
        }
        let Some(start) = self.mob_action.hold_loop_start() else {
            return;
        };
        let (command, view) = self.command_and_view();
        if !command.update_hold_loop(start, &view) {
            self.mob_action.end_hold_loop();
        }
    }

    /// `MobCharge` (0x140105950): an attack whose button stays down is held
    /// back, and goes on as a stronger one: halfway through the charge as
    /// the action after it, at full charge as the one its entry names.
    ///
    /// `MobCancelCharge` (0x140105840, 0x140105bf0) goes on with a command
    /// that follows instead, which the next tick starts: the one of the action
    /// after this one, or of a later one the longer the charge was.
    pub(crate) fn update_charge(&mut self) {
        let Some(window) = self.mob_action.charge_window() else {
            return;
        };
        let (command, view) = self.command_and_view();
        let (held, at_end) = command.update_hold_release_cancel(
            window.stops_at_end,
            window.start,
            window.end,
            &view,
        );
        let Some(ratio) = self.mob_action.update_charge(held, at_end) else {
            return;
        };
        let cur = self.mob_action.action_id();
        let charged = self
            .command
            .buffered_result()
            .resolved
            .map_or(0, |e| e.aux_22[0] as i16 as i32);
        if window.to_command {
            let steps = charged - 1 - cur;
            if charged > 0 && steps != 0 {
                self.command
                    .set_forced_command((steps as f32 * ratio) as i32);
            }
            return;
        }
        if charged <= 0 || charged == cur {
            return;
        }
        let by = ((charged - cur) as f32 * ratio) as i32;
        if by != 0 {
            self.mob_action.replace_action(cur + by);
        }
    }

    // ------------------------------------------------------------------
    // Turning around
    // ------------------------------------------------------------------

    /// Playing the turn-around before a run or an attack.
    pub fn is_turning_around(&self) -> bool {
        self.mob_action.action_id() == TURN_AROUND
    }

    /// How far the body turned, in radians, when it took over the last
    /// action's turn at the start of this one.
    pub fn root_turn(&self) -> f32 {
        self.root_turn
    }

    /// Whether the target is more than 105 degrees off the facing.
    pub(crate) fn is_target_behind(&self) -> bool {
        self.to_target()
            .is_some_and(|d| classify_relative_dir4(self.facing, d) == 1)
    }

    /// Whether the attack or skill began out of a jump (`Mob +0x1880`), until
    /// it ends. Such a one turns to a target behind it, too.
    pub(crate) fn began_from_jump(&self) -> bool {
        self.state.id == MobStateId::Skill && self.state.from_jump
    }

    /// `Mob::DelayState` (0x1400e2980): with its back to the target, the
    /// fighter turns around before the new state starts. `next` waits.
    ///
    /// While it already turns, only a backhit, an attack that turns by
    /// itself or a target that is no longer behind lets a new attack
    /// through. Any other one replaces an attack that waits, and is lost
    /// if a run does (its button press can still count after the turn).
    fn delay_state(&mut self, next: PendingState) -> bool {
        if self.is_on_pole() {
            return false;
        }
        let input = self.command.head_frame();
        let toward_back = input.dir & dir::CHARA_BACK != 0;
        let wanted = match &next {
            PendingState::Run => self.state.id != MobStateId::Skill && toward_back,
            PendingState::Skill(_, result) => {
                /// Entry `+0x2e`: the attack turns by itself.
                const NO_TURN: u16 = 2;
                matches!(self.state.id, MobStateId::ShootingFw | MobStateId::Run)
                    && result.resolved.is_none_or(|e| e.aux_22[6] != NO_TURN)
                    && !(input.buttons != 0 && toward_back)
            }
        };
        if !wanted || !self.target_behind {
            return false;
        }
        if self.is_turning_around() && self.pending.is_some() {
            if let (Some(PendingState::Skill(..)), PendingState::Skill(..)) = (&self.pending, &next)
            {
                self.pending = Some(next);
            }
            return true;
        }
        if self.homebrew.no_turn_around {
            // An attack still starts facing the target; a run turns by
            // itself.
            if let (PendingState::Skill(..), Some(d)) = (&next, self.to_target()) {
                self.face_dir(d, true);
                self.target_behind = false;
            }
            return false;
        }
        if self.turn.abs() > TURN_SETTLED || !self.mob_action.has_action(TURN_AROUND) {
            return false;
        }
        self.start_action(TURN_AROUND);
        self.move_velocity = Vec3::ZERO;
        self.pending = Some(next);
        true
    }

    /// Starts a BCM command's action, after a turn-around if it needs one.
    pub(crate) fn begin_skill(&mut self, action_id: i32, result: &CommandResult) {
        let next = PendingState::Skill(action_id, *result);
        if !self.delay_state(next) {
            self.enter_skill(action_id, result);
        }
    }

    /// `Mob::UpdateDelayedState` (0x1400e8470): once turned around, enters
    /// the state that waited. Until then the game's idle and run states do
    /// nothing (0x140133943, 0x140132310), so no guard, jump or boost can
    /// cut the turn short. Returns whether the turn took the tick.
    pub(crate) fn update_delayed_state(&mut self) -> bool {
        if !self.is_turning_around() {
            self.pending = None;
            return false;
        }
        if !self.mob_action.is_current_anim_finished() {
            return true;
        }
        self.target_behind = false;
        if let Some(PendingState::Skill(id, result)) = self.pending {
            self.enter_skill(id, &result);
            return true;
        }
        // Back to idle, which moves on in the same tick.
        self.change_state(MobStateId::Fw);
        false
    }

    /// Whether a share-state action id exists (see [`Fighter::play`]).
    pub(crate) fn has_share_action(&self, action_id: i32) -> bool {
        let base = self.mob_action.bac().share_base;
        self.mob_action.has_action(action_id + base)
    }

    fn set_airborne(&mut self) {
        self.airborne = true;
    }

    pub(crate) fn set_grounded(&mut self) {
        if self.is_on_pole() {
            return;
        }
        self.airborne = false;
        self.air_lock = false;
    }

    pub(crate) fn cur_action(&self) -> i32 {
        self.mob_action.action_id() - self.mob_action.bac().share_base
    }

    fn held(&self, bits: u32) -> bool {
        self.command.is_held(bits)
    }

    /// The pad's "super menu + ascend" chord (`m_btn18` and `m_btnA8`
    /// active): a super attack input, so no jump, rise or fall.
    fn super_chord_held(&self) -> bool {
        self.held(btn::SKILL_MOD) && self.held(btn::ASCEND)
    }

    fn stick_tilted(&self, threshold: f32) -> bool {
        self.command.is_stick_tilted(threshold)
    }

    /// `MobGetMoveInputDir` (0x14011f340): the stick on the ground plane.
    pub(crate) fn move_input_dir(&self) -> Vec3 {
        let s = self.stick_world;
        Vec3::new(s.x, 0.0, s.z).normalize_or_zero()
    }

    pub(crate) fn to_target(&self) -> Option<Vec3> {
        self.target.map(|t| t.middle() - self.middle())
    }

    /// `IsTargetWithinDistSq(-1)`: close enough to move around the target.
    fn target_in_range(&self) -> bool {
        self.to_target()
            .is_some_and(|d| d.length_squared() <= LOCK_MOVE_RANGE * LOCK_MOVE_RANGE)
    }

    /// `MobCheckGroundContact` (0x1400c3b30): within 0.2 m of the floor the
    /// fighter was last constrained to, and not on the way up.
    pub(crate) fn on_ground(&self) -> bool {
        !self.air_lock
            && !self.is_on_pole()
            && self.altitude() <= GROUND_CONTACT
            && !(self.airborne && self.is_sent_up())
    }

    /// `Mob +0x1a90` points up: a throw that has not moved the body yet counts too.
    fn is_sent_up(&self) -> bool {
        self.move_velocity.y > 0.0 || (self.is_jump_moving() && self.state.jump.velocity().y > 0.0)
    }

    /// Height of the body's feet above the floor below.
    pub fn altitude(&self) -> f32 {
        self.position.y - FIGHTER_HALF_HEIGHT - self.floor
    }

    fn can_cancel(&self, mask: u32) -> bool {
        self.command
            .can_cancel_category(mask, false, &self.mob_view())
    }

    /// Whether the fighter can move or guard from the next tick on, for the
    /// frame data of training mode. The game has no such number.
    pub fn can_act(&self) -> bool {
        !self.damage.in_hitstop
            && (self.state.id.is_neutral() || self.can_cancel(0x0002) || self.can_cancel(0x4000))
    }

    // ------------------------------------------------------------------
    // MobStateShareBase
    // ------------------------------------------------------------------

    /// `CanEnterBoostDash` (0x140118640): not while stamina-broken.
    fn can_enter_boost_dash(&self) -> bool {
        !self.held(btn::SKILL_MOD)
            && !self.stats.is_stamina_broken()
            && !self.is_barred()
            && self.command.is_boost_held()
            && self.stick_tilted(RUN_TILT)
    }

    /// `CanEnterFall` (0x140118760).
    fn can_enter_fall(&self) -> bool {
        self.in_air() && !self.super_chord_held() && self.command.is_descend_triggered()
    }

    /// `CanEnterAction` (`0x140118700`): ukemi / recovery press while
    /// knocked away, bouncing, or lying down.
    fn can_enter_action(&self) -> bool {
        !self.stats.ko
            && self.damage.recovery_lock <= 0.0
            && !self.stats.is_stamina_broken()
            && self.command.is_any_action_pressed_buffered()
    }

    /// `CanEnterGuard` (0x140118940): cannot guard while stamina-broken.
    fn can_enter_guard(&self) -> bool {
        !self.stats.is_stamina_broken()
            && !self.statuses.forbids(forbidden::GUARD)
            && !self.ai_control.is_some_and(|ai| ai.blocks_guard())
            && self.has_share_action(pick(cmn::GUARD_START, self.in_air()))
            && self.command.is_guard_held()
    }

    /// `CanEnterFlashRevive` (0x1401187f0): guard and a light attack while
    /// aiming at a fallen ally, at any distance.
    fn can_enter_flash_revive(&self) -> bool {
        /// The share of its health that it needs to have.
        const LEAST_HEALTH: f32 = 0.31;
        self.target.is_some_and(|t| t.is_fallen_ally)
            && !self.stats.ko
            && self.max_health > 0.0
            && self.health / self.max_health >= LEAST_HEALTH
            && self.command.is_guard_light_triggered()
    }

    /// The light attack has only just begun, and guard makes it a Flash Revive.
    pub(crate) fn light_attack_is_flash_revive(&self) -> bool {
        self.state.id == MobStateId::Skill
            && self.mob_action.action_id() == LIGHT_ATTACK
            && self.command.has_just_committed()
            && self.can_enter_flash_revive()
    }

    /// `CanEnterJumpHeld` (0x1401189f0).
    fn can_enter_jump_held(&self) -> bool {
        !self.super_chord_held() && !self.ai_blocks_jump() && self.command.is_ascend_held()
    }

    /// `CanEnterJumpPressed` (0x140118ab0).
    fn can_enter_jump_pressed(&self) -> bool {
        !self.super_chord_held() && !self.ai_blocks_jump() && self.command.is_ascend_pressed()
    }

    fn ai_blocks_jump(&self) -> bool {
        self.ai_control.is_some_and(|ai| ai.blocks_jump())
    }

    /// `CheckMovementTransition` (0x14011b510). `check_current` also allows
    /// the state the mob is already in.
    fn check_movement_transition(
        &self,
        check_current: bool,
        skip_rise: bool,
    ) -> Option<MobStateId> {
        use MobStateId::*;
        let st = self.state.id;
        let other = |s| check_current || st != s;
        if other(Jump) && self.can_enter_jump_pressed() && !self.in_air() {
            return Some(Jump);
        }
        if other(Fall) && self.can_enter_fall() {
            return Some(Fall);
        }
        if other(Rise) && self.in_air() && self.can_enter_jump_held() && !skip_rise {
            return Some(Rise);
        }
        if self.can_enter_guard() {
            return Some(Guard);
        }
        if other(BoostDash) && self.can_enter_boost_dash() {
            return Some(BoostDash);
        }
        if other(Run) && self.stick_tilted(RUN_TILT) {
            return Some(Run);
        }
        if other(FlashRevive) && self.can_enter_flash_revive() {
            return Some(FlashRevive);
        }
        None
    }

    /// `CheckMovementOrIdle` (0x14011b7b0).
    pub(crate) fn check_movement_or_idle(&self) -> MobStateId {
        self.check_movement_transition(false, false)
            .unwrap_or(if self.shooting.ready {
                MobStateId::ShootingFw
            } else {
                MobStateId::Fw
            })
    }

    /// `CheckCancelTransition` (0x14011b170): what the current action's
    /// cancel windows let the player switch to.
    pub(crate) fn check_cancel_transition(&mut self) -> Option<MobStateId> {
        use MobStateId::*;
        let st = self.state.id;
        let mut allow_held = !matches!(st, Jump | Rise | Fall | BoostDash);

        if self.can_cancel(0x0002) {
            if self.super_chord_held() {
                allow_held = false;
            }
            if let Some(next) = self.check_movement_transition(true, false)
                && (next != Jump || !(self.in_air() || self.no_footing))
            {
                return Some(next);
            }
        }

        if self.can_cancel(0x4000) && self.can_enter_guard() {
            return Some(Guard);
        }

        let mut check_jump = true;
        if self.can_cancel(0x2000) {
            if self.command.is_ascend_held() {
                check_jump = !self.state.jump_hold_latch;
            } else {
                self.state.jump_hold_latch = false;
            }
            if check_jump {
                if self.super_chord_held() {
                    allow_held = false;
                }
                // `CanEnterJumpBlock` (0x14011c310).
                if !self.no_footing
                    && ((allow_held && self.can_enter_jump_held()) || self.can_enter_jump_pressed())
                {
                    return Some(Jump);
                }
            }
        } else {
            self.state.jump_hold_latch = self.command.is_ascend_held();
        }

        if self.can_cancel(0x8000) {
            if !matches!(st, Jump | Rise | Fall) && self.can_enter_boost_dash() {
                return Some(BoostDash);
            }
            if !self.held(btn::SKILL_MOD) && !self.is_barred() {
                let triggered = if self.command.is_boost_pressed_buffered() {
                    self.stick_tilted(RUN_TILT)
                } else if self.command.is_boost_held() {
                    self.command.is_stick_tilt_edge(RUN_TILT)
                } else {
                    false
                };
                if triggered && !self.stats.is_stamina_broken() {
                    return Some(BoostDash);
                }
            }
        }

        if st == Guard && self.can_enter_flash_revive() || self.light_attack_is_flash_revive() {
            return Some(FlashRevive);
        }
        None
    }

    fn guard_ids(&self) -> (i32, i32, i32) {
        (
            pick(cmn::GUARD_START, self.in_air()),
            pick(cmn::GUARD_LOOP, self.in_air()),
            pick(cmn::GUARD_END, self.in_air()),
        )
    }

    fn idle_id(&self) -> i32 {
        self.idle_of(self.in_air())
    }

    /// `Mob::PlayAction`: some transformations stand and hover their own way,
    /// and the poisoned stagger.
    fn idle_of(&self, in_air: bool) -> i32 {
        if self.statuses.is_poisoned() {
            return pick(cmn::STUN_START, in_air);
        }
        let usual = pick([cmn::IDLE_GROUND, cmn::IDLE_AIR], in_air);
        let own = self.form().and_then(|form| form.idles());
        own.map(|ids| pick(ids, in_air))
            .filter(|id| self.has_share_action(*id))
            .unwrap_or(usual)
    }

    /// Whether share action `id` is playing and has run out.
    fn finished(&self, id: i32) -> bool {
        self.cur_action() == id && self.mob_action.is_current_anim_finished()
    }

    // ------------------------------------------------------------------
    // The machine
    // ------------------------------------------------------------------

    /// Starts a BCM command's action: the game's switch to
    /// `MobShareStateSkill` (`OnEnter`, 0x140133b20).
    pub fn enter_skill(&mut self, action_id: i32, result: &CommandResult) {
        /// `ActivatorState` bits of the jump attacks.
        const FROM_JUMP: u32 = 0x60;
        /// Skill actions never carry a jump on.
        const FIRST_SKILL_ACTION: i32 = 0x5dc;
        let prev = self.state.id;
        let jump = self.state.jump;
        let time = self.state.timer;
        // Deduct BCM resource costs (`ki_cost`, `stamina_cost`, `health_cost`).
        let blow = (result.resolved).and_then(|e| dual::blow_of(&e, result.skill_slot()));
        if let (Some(entry), Some(_)) = (result.resolved, blow) {
            if let Some(price) = dual::price(&entry, self.mob_action.bac()) {
                self.pay(price);
            }
        } else if let Some(entry) = result.resolved {
            let ki_cost = entry.ki_cost();
            if ki_cost != 0 && !self.keeps_ki() {
                self.use_ki(f32::from(ki_cost));
            }
            let stamina_cost = stamina_cost(&entry, self.stamina_cost_rate());
            if stamina_cost > 0.0 && !self.is_free(free::STAMINA) {
                self.stamina = (self.stamina - stamina_cost).max(0.0);
            }
            let hp_cost = entry.health_cost();
            if hp_cost != 0 && !self.is_free(free::HEALTH) {
                self.health = (self.health - f32::from(hp_cost)).max(1.0);
            }
            // An attack that costs nothing gives some ki, hit or miss (`Mob::ChangeState`).
            if action_id < FIRST_SKILL_ACTION
                && !matches!(entry.receiver_type, 2..=4)
                && ki_cost == 0
                && entry.cost_44() <= 0.0
            {
                MobStats::add_ki(&mut self.ki, self.max_ki, self.stats.ki_gain_rate);
            }
        }
        self.change_state(MobStateId::Skill);
        self.dual.blow = blow.map(|(blow, _)| blow);
        self.state.skill_grab_actions = result.resolved.and_then(|e| {
            let atk = e.aux_22[2] as i16 as i32;
            let vic = e.aux_22[3] as i16 as i32;
            if (atk <= 0 && vic <= 0) || atk < 0 || vic < 0 {
                return None;
            }
            let base = result.action_base()?;
            Some((atk + base, vic + base))
        });
        self.start_action(action_id);
        let states = result.resolved.map_or(0, |e| e.bac_entry_id_1c);
        // `Mob +0x1880`, for skills as well.
        self.state.from_jump = states & FROM_JUMP != 0 && prev == MobStateId::Jump;
        if self.state.from_jump && action_id < FIRST_SKILL_ACTION {
            // The attack rides on the jump.
            self.state.jump = jump;
            self.state.timer = time;
        } else if self.target.is_none() && prev != MobStateId::Skill && self.stick_tilted(0.2) {
            self.face_dir(self.move_input_dir(), false);
        }
    }

    /// `Mob::ChangeState`: the old state's exit, then the new one's entry.
    pub(crate) fn change_state(&mut self, next: MobStateId) {
        if next == MobStateId::Run && self.delay_state(PendingState::Run) {
            return;
        }
        self.pending = None;
        self.statuses.on_state_change(next);
        self.sub_buffer.clear();
        self.state.changes = self.state.changes.wrapping_add(1);
        self.damage.clear_slow();
        if next != MobStateId::Skill {
            // `Mob::SetupState`: the BCM tree restarts from its root. After
            // a turn-around the game does it on the step from Fw to
            // `ShootingFw`, in the same tick.
            // Both sides of a throw keep their place, so a skill can go on after
            // its throw; only an evasive skill (slot 6) ends for the thrown one.
            let keeps_place = match next {
                MobStateId::LockSkill => true,
                MobStateId::LockSkillDamage => self.command.buffered_skill_slot() != Some(6),
                _ => false,
            };
            if !keeps_place {
                self.command.reset_bcm_state();
            }
            self.state.skill_grab_actions = None;
        }
        if next != MobStateId::LockSkillDamage {
            self.grab.evasive_lock = None;
        }
        // Exit cleanup for lock-skill states (`MobShareStateLockSkill*::OnExit`).
        match self.state.id {
            MobStateId::LockSkill => {
                self.chara_collision = true;
                self.grab.clear_on_exit();
            }
            MobStateId::LockSkillDamage => {
                self.chara_collision = true;
                self.borrow_bac(None);
                if !self.grab.released {
                    self.facing = self.grab.start_dir;
                    self.turn = 0.0;
                }
                self.grab.clear_on_exit();
            }
            MobStateId::Dokabaki => {
                self.phys_mass = DEFAULT_PHYS_MASS;
                self.clash = None;
            }
            _ => {}
        }
        if !next.is_dual() {
            self.leave_dual();
        }
        self.state.prev_id = self.state.id;
        self.state.id = next;
        // `Mob::SetupState`, ahead of the state's own `OnEnter`.
        if self.no_footing {
            self.set_airborne();
        }
        self.state.timer = 0.0;
        self.move_velocity = Vec3::ZERO;
        self.state.jump = JumpMotion::default();
        self.state.from_jump = false;
        self.turn_rate = TURN_RATE;
        // `Mob::ResetDamageState` when leaving damage states for neutral/action/guard.
        if self.state.prev_id.is_damage_state() && !next.is_damage_state() {
            self.damage.reset_reaction_physics();
            self.stats.reset_combo();
        }
        match next {
            MobStateId::Fw => self.fw_enter(),
            MobStateId::Run => self.run_enter(),
            MobStateId::Jump => self.jump_enter(),
            MobStateId::Rise => self.rise_enter(),
            MobStateId::Fall => self.fall_enter(),
            MobStateId::BoostDash => self.boost_dash_enter(),
            MobStateId::Guard => self.guard_enter(),
            MobStateId::ShootingFw => self.shooting_fw_enter(),
            MobStateId::Bound => self.bound_enter(),
            MobStateId::Down => self.down_enter(),
            MobStateId::Wakeup => self.wakeup_enter(),
            MobStateId::DownRecovery => self.down_recovery_enter(),
            MobStateId::Skill => {}
            MobStateId::Damage => self.damage_enter(),
            MobStateId::DamageAir => self.damage_air_enter(),
            MobStateId::DamageGuard => self.damage_guard_enter(),
            MobStateId::GuardBreak => self.guard_break_enter(),
            MobStateId::YorokeDamage => self.yoroke_damage_enter(),
            // Fighter::dodge picks the action.
            MobStateId::SwaySkill
            | MobStateId::SwayGks
            | MobStateId::SwayFok
            | MobStateId::SwayAvater => {}
            MobStateId::FloatDown => self.float_down_enter(),
            MobStateId::BlowDown => self.blow_down_enter(),
            MobStateId::SpinDown => self.spin_down_enter(),
            MobStateId::WallDown => self.wall_down_enter(),
            MobStateId::KuzureDown => self.kuzure_down_enter(),
            MobStateId::SquashDown => self.squash_down_enter(),
            MobStateId::LargeShotDamage => self.large_shot_damage_enter(),
            MobStateId::Stun => self.stun_enter(),
            MobStateId::Taiyou => self.taiyou_enter(),
            MobStateId::ShockDamage => self.shock_damage_enter(),
            MobStateId::SleepDamage => self.sleep_damage_enter(),
            MobStateId::ParalysisDamage => self.paralysis_damage_enter(),
            MobStateId::StopDamage | MobStateId::TimeStopDamage => self.stop_enter(),
            MobStateId::CmnReaction => self.cmn_reaction_enter(),
            MobStateId::LockSkill => self.lock_skill_enter(),
            MobStateId::LockSkillDamage => self.lock_skill_damage_enter(),
            MobStateId::Dead => self.dead_enter(),
            MobStateId::Recovery => self.play_or_finish(pick(cmn::REST_START, self.in_air())),
            MobStateId::JustGuard => self.just_guard_enter(),
            MobStateId::JustGuardDamage => self.just_guard_damage_enter(),
            // The body keeps the pose of the hit until the freeze is over.
            MobStateId::Dokabaki => {}
            MobStateId::DualStarterWait => {}
            MobStateId::DualStarterDamage => self.blow_down_enter(),
            MobStateId::DualOwnerWait | MobStateId::DualPartnerWait => self.dual_wait_enter(),
            // They go on charging until they are called.
            MobStateId::DualOwner | MobStateId::DualPartner => {}
            MobStateId::DualTargetFlight | MobStateId::DualTarget => self.dual_target_enter(),
            MobStateId::FlashRevive => self.play_or_finish(cmn::FLASH_REVIVE),
        }
    }

    /// One tick of the current state's `OnUpdate`, then any state change
    /// it asks for.
    pub(crate) fn update_state(&mut self, dt: f32) {
        let next = match self.state.id {
            MobStateId::Fw => self.fw_update(dt),
            MobStateId::Run => self.run_update(dt),
            MobStateId::Jump => self.jump_update(dt),
            MobStateId::Rise => self.rise_update(),
            MobStateId::Fall => self.fall_update(),
            MobStateId::BoostDash => self.boost_dash_update(),
            MobStateId::Guard => self.guard_update(),
            MobStateId::ShootingFw => self.shooting_fw_update(),
            MobStateId::Bound => self.bound_update(),
            MobStateId::Down => self.down_update(dt),
            MobStateId::Wakeup => self.wakeup_update(),
            MobStateId::DownRecovery => self.down_recovery_update(),
            MobStateId::Skill => self.skill_update(dt),
            MobStateId::Damage => self.damage_update(),
            MobStateId::DamageAir => self.damage_air_update(),
            MobStateId::DamageGuard => self.damage_guard_update(),
            MobStateId::GuardBreak => self.guard_break_update(),
            MobStateId::YorokeDamage => self.yoroke_damage_update(),
            MobStateId::SwaySkill => self.sway_skill_update(),
            MobStateId::SwayGks | MobStateId::SwayFok | MobStateId::SwayAvater => {
                self.sway_update()
            }
            MobStateId::FloatDown => self.float_down_update(dt),
            MobStateId::BlowDown => self.blow_down_update(dt),
            MobStateId::SpinDown => self.spin_down_update(dt),
            MobStateId::WallDown => self.wall_down_update(dt),
            MobStateId::KuzureDown => self.kuzure_down_update(),
            MobStateId::SquashDown => self.squash_down_update(),
            MobStateId::LargeShotDamage => self.large_shot_damage_update(),
            MobStateId::Stun => self.stun_update(dt),
            MobStateId::Taiyou => self.taiyou_update(),
            MobStateId::ShockDamage => self.shock_damage_update(),
            MobStateId::SleepDamage => self.sleep_damage_update(),
            MobStateId::ParalysisDamage => self.paralysis_damage_update(),
            MobStateId::StopDamage | MobStateId::TimeStopDamage => self.stop_update(),
            MobStateId::CmnReaction => self.cmn_reaction_update(),
            MobStateId::LockSkill => self.lock_skill_update(),
            MobStateId::LockSkillDamage => self.lock_skill_damage_update(dt),
            MobStateId::Dead => None,
            MobStateId::Recovery => self.recovery_update(dt),
            MobStateId::JustGuard => self.just_guard_update(dt),
            MobStateId::JustGuardDamage => self.just_guard_damage_update(dt),
            MobStateId::Dokabaki => self.dokabaki_update(),
            MobStateId::DualStarterWait => self.dual_starter_wait_update(),
            MobStateId::DualStarterDamage => self.blow_down_update(dt),
            MobStateId::DualOwnerWait | MobStateId::DualPartnerWait => self.dual_wait_update(),
            MobStateId::DualOwner | MobStateId::DualPartner => self.dual_attack_update(),
            MobStateId::DualTargetFlight => self.dual_flight_update(),
            MobStateId::DualTarget => self.dual_target_update(),
            MobStateId::FlashRevive => self.flash_revive_update(),
        };
        if let Some(next) = next {
            let from = self.state.id;
            self.change_state(next);
            // Hits that throw their victim have set the way of the fall.
            let had_no_throw = from.is_idle()
                || matches!(from, MobStateId::LargeShotDamage | MobStateId::CmnReaction);
            if next == MobStateId::FloatDown && had_no_throw {
                self.start_fall();
            }
        }
    }

    // Fw (0x14012bf00 / 0x14012c110) ------------------------------------

    fn fw_enter(&mut self) {
        self.state.pending_end_bac = -1;
        // With a target, idle in the air tilts to it at once.
        self.state.hover_timer = if self.target.is_some() {
            HOVER_TILT_SECONDS
        } else {
            0.0
        };
        let mut bac = self.idle_id();
        if self.state.prev_id == MobStateId::Guard {
            let (_, _, end) = self.guard_ids();
            if end != self.cur_action() && self.has_share_action(end) {
                bac = end;
                self.state.pending_end_bac = end;
            }
        }
        if !self.fw_hover_tilt(0.0) {
            if bac == cmn::IDLE_AIR {
                bac = self.hover_id(self.pitch);
            }
            self.play(bac);
        }
    }

    /// `SelectHoverTiltBac`: idle in the air for a body pitch.
    fn hover_id(&self, pitch: f32) -> i32 {
        let id = if pitch > HOVER_TILT {
            cmn::HOVER_UP
        } else if pitch < -HOVER_TILT {
            cmn::HOVER_DOWN
        } else {
            return cmn::IDLE_AIR;
        };
        if self.has_share_action(id) {
            id
        } else {
            cmn::IDLE_AIR
        }
    }

    /// `UpdateHoverTilt`: idle in the air turns to a target that is well
    /// above or below. A target at the same height does not turn the body.
    fn fw_hover_tilt(&mut self, dt: f32) -> bool {
        let Some(d) = self.to_target() else {
            return false;
        };
        if !matches!(
            self.cur_action(),
            cmn::IDLE_AIR | cmn::HOVER_UP | cmn::HOVER_DOWN
        ) {
            return false;
        }
        let pitch = pitch_of(d).clamp(-HOVER_MAX_PITCH, HOVER_MAX_PITCH);
        if (pitch - self.pitch).abs() <= HOVER_TILT {
            return false;
        }
        self.state.hover_timer += dt;
        // Half a tick early: the game counts whole frames.
        if self.state.hover_timer + 0.5 / TICK_RATE_HZ < HOVER_TILT_SECONDS
            || pitch.abs() <= HOVER_TILT
        {
            return false;
        }
        self.play(self.hover_id(pitch));
        self.state.hover_timer = 0.0;
        self.face_dir(d, false);
        self.pitch_to = pitch;
        true
    }

    fn fw_update(&mut self, dt: f32) -> Option<MobStateId> {
        // A fighter without health left, as after a clash, goes down.
        if self.stats.ko {
            return Some(if self.in_air() {
                MobStateId::KuzureDown
            } else {
                MobStateId::FloatDown
            });
        }
        if let Some(next) = self.check_movement_transition(false, false) {
            return Some(next);
        }
        if self.shooting.ready {
            // The end of a guard is shown first.
            let after_guard = matches!(
                self.state.prev_id,
                MobStateId::Guard | MobStateId::DamageGuard
            );
            let (_, _, end) = self.guard_ids();
            if !after_guard || end != self.cur_action() || self.finished(end) {
                return Some(MobStateId::ShootingFw);
            }
        }
        self.idle_update_action();
        self.fw_hover_tilt(dt);
        None
    }

    /// What both idle states do about their action: a finished one makes way
    /// for the idle, and the floor decides between ground and air.
    fn idle_update_action(&mut self) {
        let finished = self.mob_action.is_current_anim_finished();
        if self.state.pending_end_bac >= 0 && self.state.pending_end_bac == self.cur_action() {
            if finished {
                self.play(self.idle_id());
                self.state.pending_end_bac = -1;
            }
        } else if cmn::STUN_START.contains(&self.cur_action()) && finished {
            self.play(pick(cmn::STUN_LOOP, self.in_air()));
        } else if cmn::STUN_LOOP.contains(&self.cur_action()) {
            if !self.statuses.is_poisoned() {
                self.play(pick(cmn::STUN_END, self.in_air()));
            }
        } else if finished {
            self.play(self.idle_id());
            self.state.pending_end_bac = -1;
        }
        let on_ground = self.on_ground() && !self.no_footing;
        if self.in_air() && on_ground {
            let tilted = self.pitch.abs() > LANDING_TILT;
            self.set_grounded();
            self.play(if tilted {
                cmn::JUMP + jump::LAND
            } else {
                self.idle_of(false)
            });
        } else if !self.in_air() && !on_ground {
            self.set_airborne();
            self.play(self.idle_of(true));
        }
    }

    // ShootingFw (0x1401336c0 / 0x140133910) -----------------------------

    fn shooting_fw_enter(&mut self) {
        self.state.pending_end_bac = -1;
        let mut bac = self.idle_id();
        if matches!(
            self.state.prev_id,
            MobStateId::Guard | MobStateId::DamageGuard
        ) {
            let (_, _, end) = self.guard_ids();
            if end != self.cur_action() && self.has_share_action(end) {
                bac = end;
                self.state.pending_end_bac = end;
            }
        }
        if bac == self.idle_of(true) {
            if bac == cmn::IDLE_AIR {
                // The pitch the body is on its way to: `Mob +0x1cbc`.
                bac = self.hover_id(self.pitch_to);
            }
            self.set_airborne();
        }
        if bac != self.cur_action() {
            self.play(bac);
        }
    }

    /// Unlike Fw, this never tilts the body to a target above or below, and
    /// a held jump button does not lift it: it takes a new press.
    fn shooting_fw_update(&mut self) -> Option<MobStateId> {
        // The other way round than in Fw.
        if let Some(next) = self.ko_fall() {
            return Some(next);
        }
        if self.is_turning_around() {
            return None;
        }
        if let Some(next) = self.check_movement_transition(false, false) {
            let on_ground = self.on_ground();
            match next {
                MobStateId::Run if on_ground => self.set_grounded(),
                MobStateId::Rise if !self.can_enter_jump_pressed() => return None,
                MobStateId::Fall if self.super_chord_held() || on_ground => return None,
                _ => {}
            }
            return Some(next);
        }
        self.idle_update_action();
        self.help_fallen_ally()
    }

    /// Holds a hand out over a fallen ally in reach, and stops when it is no
    /// longer one.
    fn help_fallen_ally(&mut self) -> Option<MobStateId> {
        let target = self.target.filter(|t| t.is_fallen_ally);
        if self.cur_action() == cmn::HELP_UP {
            let Some(target) = target else {
                return Some(self.check_movement_or_idle());
            };
            self.face_dir(target.position - self.position, true);
        } else if let Some(target) = target
            && self.position.distance_squared(target.position) <= HELP_RANGE_SQUARED
            && self.has_share_action(cmn::HELP_UP)
        {
            self.play(cmn::HELP_UP);
        }
        None
    }

    // Flash Revive (0x14012b980 / 0x14012b9c0) ----------------------------

    fn flash_revive_update(&mut self) -> Option<MobStateId> {
        let is_over = !self.mob_action.is_active() || self.mob_action.is_current_anim_finished();
        is_over.then(|| self.check_movement_or_idle())
    }

    // Run (0x140132180 / 0x1401322f0) ------------------------------------

    fn run_enter(&mut self) {
        self.state.rising = self.state.prev_id == MobStateId::Rise;
        self.state.falling = self.state.prev_id == MobStateId::Fall;
        self.state.free_run = false;
        self.state.since_turn = 0.0;
        self.run_update_vertical_input();
        self.run_select_move_bac(true);
        self.run_update_facing();
        self.run_update_vertical_move();
    }

    /// `UpdateVerticalInput` (0x14012e7c0).
    fn run_update_vertical_input(&mut self) {
        if !self.command.is_ascend_held() {
            self.state.rising = false;
        }
        if !self.command.is_descend_held() {
            self.state.falling = false;
        }
        if self.state.falling && !self.airborne {
            self.state.falling = false;
        }
    }

    fn run_update(&mut self, dt: f32) -> Option<MobStateId> {
        self.state.timer += dt;
        self.state.since_turn += dt;
        self.run_update_vertical_input();
        let tilted = self.command.stick_tilt() > 0.0;
        match self.check_movement_transition(false, false) {
            Some(MobStateId::Rise) if tilted => self.state.rising = true,
            Some(MobStateId::Fall) if tilted => self.state.falling = true,
            Some(next) => return Some(next),
            None => {
                if !self.stick_tilted(RUN_KEEP_TILT) {
                    if self.state.rising {
                        return Some(MobStateId::Rise);
                    }
                    if self.state.falling {
                        return Some(MobStateId::Fall);
                    }
                    return Some(MobStateId::Fw);
                }
            }
        }
        if self.state.falling {
            self.state.rising = false;
        }
        if self.on_ground() {
            self.state.falling = false;
        }
        self.run_select_move_bac(false);
        self.run_update_facing();
        self.run_update_vertical_move();
        None
    }

    /// `SelectMoveBac` (0x1401325f0): near the target the fighter flies
    /// around it, facing it; otherwise it runs or flies where the stick
    /// points. In the air, one turns into the other only after
    /// [`RUN_MODE_SECONDS`]. A finished non-looping action is replayed (the
    /// game's move actions loop).
    fn run_select_move_bac(&mut self, entering: bool) {
        if !entering && self.state.timer < RUN_RESELECT_SECONDS {
            return;
        }
        let settled = self.state.since_turn >= RUN_MODE_SECONDS;
        // Homebrew: a target keeps the fighter facing it all through the air.
        let bound = self.homebrew.keep_strafing
            && self.target.is_some()
            && (self.state.rising || (self.in_air() && (self.no_footing || !self.on_ground())));
        let free = !self.target_in_range() && !bound;
        if free && (self.target.is_none() || !self.in_air() || settled) {
            self.state.free_run = true;
            self.state.since_turn = 0.0;
        } else if !free && settled {
            self.state.free_run = false;
            self.state.since_turn = 0.0;
        }

        let dir = self.move_input_dir();
        let bac = if self.state.free_run {
            let in_air = self.no_footing || !self.on_ground();
            if self.state.rising || self.state.falling || in_air {
                self.set_airborne();
                cmn::MOVE_AIR
            } else {
                self.set_grounded();
                cmn::MOVE_GROUND
            }
        } else {
            self.set_airborne();
            match classify_relative_dir4(self.to_target().unwrap_or(self.facing), dir) {
                0 => cmn::MOVE_AIR,
                c => cmn::STRAFE[c as usize - 1],
            }
        };
        if bac != self.cur_action() || self.mob_action.is_current_anim_finished() {
            let another = bac != self.cur_action();
            self.state.timer = 0.0;
            self.play(bac);
            let vertical = self.state.rising || self.state.falling;
            if if entering { vertical } else { another } {
                self.mob_action.restart_blend(RUN_TURN_BLEND);
            }
            if self.state.free_run {
                self.face_dir(dir, false);
            }
        }
        self.strafing = !self.state.free_run;
    }

    /// `UpdateFacing` (0x14012e720). Free movement turns by its action
    /// (movement flag 0x20).
    fn run_update_facing(&mut self) {
        let vertical = self.state.rising || self.state.falling;
        if self.state.free_run {
            self.pitch_to = 0.0;
        } else {
            self.face_target(!vertical && self.in_air(), true);
        }
        // `GetElapsedTime` (0x1401320a0): the turn blend per frame.
        self.turn_rate = if self.in_air() && self.target.is_none() {
            0.125
        } else {
            0.25
        };
    }

    /// `UpdateVerticalMove` (0x140133230).
    fn run_update_vertical_move(&mut self) {
        self.move_velocity = if !self.state.rising && (!self.state.falling || self.on_ground()) {
            Vec3::ZERO
        } else if self.state.rising {
            Vec3::Y * VERTICAL_SPEED
        } else {
            -Vec3::Y * VERTICAL_SPEED
        };
    }

    // Jump (0x14012f1f0 / 0x14012f880) ------------------------------------

    /// `OnEnter`: which way the jump goes, and its lift-off speed.
    fn jump_enter(&mut self) {
        let from_air = self.in_air() && self.altitude() >= LOW_ALTITUDE;
        let params = self.mob_action.bac().params();
        let input = self.move_input_dir();
        let table = if !self.stick_tilted(RUN_TILT) {
            0
        } else if self.target_in_range()
            && self
                .to_target()
                .is_some_and(|d| classify_relative_dir4(d, input) == 1)
        {
            jump::BACK
        } else {
            jump::FORWARD
        };
        let mut action = cmn::JUMP + table + jump::START;
        if !self.has_share_action(action) {
            // Most jumps have no crouch and lift off at once.
            self.set_airborne();
            action = cmn::JUMP + table + jump::UP;
        }
        self.play(action);
        let (velocity, gravity) = match table {
            jump::FORWARD => {
                let dir = self.jump_dir(JUMP_SNAP_COS);
                self.face_dir(dir, false);
                (dir * -params.move_speed, params.move_gravity)
            }
            jump::BACK => {
                self.face_dir(-input, false);
                (input * -params.move_speed, params.move_gravity)
            }
            _ => (Vec3::ZERO, params.neutral_gravity),
        };
        let up = if table == 0 {
            params.neutral_up
        } else {
            params.move_up
        };
        self.state.jump = JumpMotion {
            active: true,
            time: 0.0,
            velocity: velocity + Vec3::Y * up,
            // `GetJumpAccel`
            gravity: if gravity != 0.0 {
                gravity
            } else {
                params.gravity
            },
            from_air,
            start_y: self.position.y,
            table: cmn::JUMP + table,
        };
        self.state.held_time = 0.0;
        self.pitch_to = 0.0;
    }

    /// `IsJumpMoving` (0x14011c190): off the ground and not landed again.
    fn is_jump_moving(&self) -> bool {
        let phase = self.cur_action() - self.state.jump.table;
        self.state.jump.active && self.in_air() && phase != jump::START && phase != jump::LAND
    }

    /// `MoveJump` (0x14011c360): this tick's step along the jump.
    pub(crate) fn jump_move(&mut self) -> Vec3 {
        let jump = self.state.jump;
        // The tick that starts the jump does not move yet.
        if !self.is_jump_moving() || jump.time == 0.0 {
            return Vec3::ZERO;
        }
        let mut step = jump.velocity() + Vec3::Y * (jump.gravity * 0.5);
        if jump.from_air {
            step.y = step.y.max(jump.start_y - self.position.y);
        }
        step
    }

    /// `CheckJumpLanding` (0x14011c120).
    fn jump_reached_ground(&self) -> bool {
        let jump = &self.state.jump;
        (jump.from_air && jump.velocity().y < 0.0 && self.position.y - 0.25 <= jump.start_y)
            || self.on_ground()
    }

    fn jump_land(&mut self) {
        if !self.state.jump.from_air || self.on_ground() {
            self.set_grounded();
            self.state.jump.from_air = false;
        }
        self.play(self.state.jump.table + jump::LAND);
    }

    fn jump_update(&mut self, dt: f32) -> Option<MobStateId> {
        if self.command.is_ascend_held() {
            self.state.held_time += dt;
        } else {
            self.state.held_time = 0.0;
        }
        if self.is_jump_moving() {
            self.state.jump.time += dt;
        }
        if let Some(next) = self.check_cancel_transition()
            && (next != MobStateId::Jump || (self.on_ground() && !self.no_footing))
        {
            return Some(next);
        }
        if self.can_enter_fall() {
            return Some(MobStateId::Fall);
        }
        if self.state.held_time > self.mob_action.bac().params().blend_time {
            return Some(MobStateId::Rise);
        }

        let table = self.state.jump.table;
        if self.finished(table + jump::LAND) {
            return Some(self.check_movement_or_idle());
        }
        if self.finished(table + jump::START) {
            self.set_airborne();
            self.play(table + jump::UP);
        } else if self.finished(table + jump::PRE_LAND) {
            self.jump_land();
        } else if self.cur_action() == table + jump::AIR {
            let speed = self.state.jump.velocity().y;
            let height = if self.state.jump.from_air {
                self.position.y - self.state.jump.start_y
            } else {
                self.altitude()
            };
            if self.has_share_action(table + jump::PRE_LAND)
                && height - speed < 2.5
                && speed <= -0.1
            {
                self.play(table + jump::PRE_LAND);
            } else if self.jump_reached_ground() {
                self.jump_land();
            }
        } else if self.finished(table + jump::UP) {
            self.play(table + jump::AIR);
        }
        None
    }

    // Rise (0x140131e00 / 0x140131e70) -----------------------------------

    fn rise_enter(&mut self) {
        self.set_airborne();
        self.play(cmn::RISE);
    }

    fn rise_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.can_enter_fall() {
            return Some(MobStateId::Fall);
        }
        let alt = self.altitude();
        let off_hover = !(RISE_HOVER_ALT - 0.25..RISE_HOVER_ALT + 0.25).contains(&alt);
        if off_hover && !self.command.is_ascend_held() {
            return Some(self.check_movement_or_idle());
        }
        if self.stick_tilted(RUN_TILT) {
            return Some(MobStateId::Run);
        }
        if self.mob_action.is_current_anim_finished() {
            self.play(cmn::RISE);
        }
        None
    }

    // Fall (0x14012b780 / 0x14012b7f0) -----------------------------------

    fn fall_enter(&mut self) {
        self.pitch_to = 0.0;
        self.play(cmn::FALL);
    }

    fn fall_update(&mut self) -> Option<MobStateId> {
        let landing = cmn::JUMP + jump::LAND;
        if self.finished(landing) {
            return Some(self.check_movement_or_idle());
        }
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.stick_tilted(RUN_TILT) {
            return Some(MobStateId::Run);
        }
        if self.cur_action() == landing {
            return None;
        }
        if self.on_ground() {
            if self.no_footing {
                return Some(MobStateId::ShootingFw);
            }
            self.set_grounded();
            self.play(landing);
            return None;
        }
        if !self.command.is_descend_held() {
            return Some(self.check_movement_or_idle());
        }
        if self.mob_action.is_current_anim_finished() {
            self.play(cmn::FALL);
        }
        None
    }

    // BoostDash (0x140123000 / 0x140123350) ------------------------------

    /// `MobCheckTransformReset(-1)`: a dash this low is on foot.
    fn boost_dash_ground_if_low(&mut self) {
        if self.altitude() < LOW_ALTITUDE {
            self.pitch_to = 0.0;
            self.set_grounded();
        }
    }

    /// Whether the boost dash has its aura now. It does from the start of the
    /// loop until the stop begins (`MobShareStateBoostDash::IsDashLoopBac`).
    pub fn has_boost_aura(&self) -> bool {
        /// The loops of two forms that dash while they guard.
        const FORM_LOOPS: [i32; 2] = [0x0b, 0x1c7];
        let action = self.cur_action();
        self.state.id == MobStateId::BoostDash
            && (action == cmn::BOOST_LOOP || FORM_LOOPS.contains(&action))
    }

    fn boost_dash_enter(&mut self) {
        let from = self.cur_action();
        self.state.entry_action = from;
        self.state.dash_descend = false;
        self.state.dash_ascend = false;
        self.state.back_dash_timer = None;
        self.boost_dash_ground_if_low();
        self.play(if cmn::FLIPS.contains(&from) {
            cmn::FLIP_BOOST_START
        } else {
            cmn::BOOST_START
        });
        let dir = self.move_input_dir();
        self.state.dash_dir = dir;
        if self.target_in_range()
            && self
                .to_target()
                .is_some_and(|d| classify_relative_dir4(dir, d) == 1)
        {
            // Time to let go and step back, before the body turns away.
            self.state.back_dash_timer = Some(BACK_DASH_TURN_FRAMES);
        }
        if self.state.prev_id == MobStateId::Jump {
            self.face_dir(dir, true);
        } else if self.state.back_dash_timer.is_none() {
            self.face_dir(dir, false);
        }
    }

    fn is_step_action(&self) -> bool {
        let cur = self.cur_action();
        (cmn::STEP_FWD[0]..=cmn::STEP_SIDE2[1]).contains(&cur) || cmn::FLIP_STEPS.contains(&cur)
    }

    fn boost_dash_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let stopping = self.cur_action() == cmn::BOOST_STOP || self.is_step_action();
        if stopping && self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        if matches!(self.cur_action(), cmn::BOOST_START | cmn::FLIP_BOOST_START) {
            if !self.can_enter_boost_dash() {
                // Let go during the start: a step in the dash direction.
                self.boost_dash_step();
            } else if self.mob_action.is_current_anim_finished() {
                self.set_airborne();
                self.play(cmn::BOOST_LOOP);
                self.state.back_dash_timer = None;
            }
        }
        if let Some(left) = self.state.back_dash_timer {
            self.state.back_dash_timer = left.checked_sub(1);
            if left == 0 {
                self.face_dir(self.state.dash_dir, true);
            }
        }
        let broken = self.stats.is_stamina_broken();
        let exhausted = self.stamina <= 0.0 && !broken;
        if exhausted {
            self.stats
                .start_stamina_break(-1.0, &mut self.stamina, self.max_stamina);
        }
        let looping = self.cur_action() == cmn::BOOST_LOOP;
        if exhausted || (looping && (broken || !self.stick_tilted(RUN_TILT))) {
            self.boost_dash_ground_if_low();
            self.play(cmn::BOOST_STOP);
        }
        if self.cur_action() == cmn::BOOST_LOOP {
            self.stats
                .drain_stamina(&mut self.stamina, BOOST_STAMINA_PER_FRAME);
        }
        self.boost_dash_steer();
        if !(self.is_step_action() && self.super_chord_held()) {
            self.boost_dash_pitch_input();
        }
        None
    }

    /// `UpdateSteering` (0x140123f30) and the facing after it: a dash in the
    /// target's general direction speeds up and points at its height. (Its
    /// way along the ground is `MobGetJumpDir`'s, in the action's movement.)
    fn boost_dash_steer(&mut self) {
        let mut speed = 1.0;
        self.turn_rate = 0.125;
        let mut pitch = 0.0;
        if let Some(d) = self.to_target() {
            let ahead = self
                .facing
                .dot(Vec3::new(d.x, 0.0, d.z).normalize_or_zero());
            // The homing cone is a quarter turn to either side.
            if ahead >= 0.0 {
                let scale = ahead * ahead;
                self.turn_rate = TURN_RATE;
                pitch = pitch_of(d) * scale;
                if self.cur_action() == cmn::BOOST_LOOP {
                    speed += scale * (d.length() / LOCK_MOVE_RANGE).clamp(0.1, 1.0);
                }
            }
        }
        self.mob_action.set_anim_speed(speed);
        if self.is_step_action() && self.target_in_range() {
            self.face_target(true, true);
        } else {
            self.pitch_to = pitch;
        }
    }

    /// `UpdatePitchInput` (0x140124750): ascend and descend tilt the dash.
    fn boost_dash_pitch_input(&mut self) {
        if self.command.is_descend_triggered() {
            self.state.dash_descend = true;
        }
        if !self.command.is_ascend_held() && !self.command.is_descend_held() {
            self.state.dash_descend = false;
        }
        self.state.dash_ascend = self.can_enter_jump_held();
        let share = (self.pitch.abs() / BOOST_MAX_PITCH).min(1.0);
        let step = (1.0 - share) * BOOST_PITCH_STEP;
        if self.state.dash_descend {
            let mut pitch = self.pitch - step;
            // Level out just above the ground.
            let height = self.altitude();
            if pitch < 0.0 && height < 3.0 {
                pitch *= ((height - 0.25) / 2.75).max(0.0);
            }
            self.pitch_to = pitch.max(-BOOST_MAX_PITCH);
        } else if self.state.dash_ascend {
            self.pitch_to = (self.pitch + step).min(BOOST_MAX_PITCH);
        }
    }

    /// `IsUndirectedBac` (`MobShareStateBoostDash.cpp:285`): standing,
    /// flip, and step actions always reclassify the next step against the
    /// target instead of inheriting the previous action's side.
    fn is_undirected_bac(bac_id: i32) -> bool {
        (0x0d..=0x14).contains(&bac_id)
            || matches!(
                bac_id,
                0x00 | 0x01 | 0x2bc | 0x2c4 | 0x2c6 | 0x2c7 | 0x2c9 | 0x2ca | 0x2cc | 0x2cd
            )
    }

    /// `DirectionOfBac` (`MobShareStateBoostDash.cpp:324`): out of lock
    /// range, strafing actions keep their side; other directed actions step
    /// forward.
    fn direction_of_bac(bac_id: i32) -> u8 {
        match bac_id {
            0x04 | 0x89a | 0x89f => 1,
            0x05 | 0x89b | 0x8a0 => 3,
            0x06 | 0x89c | 0x8a1 => 2,
            _ => 0,
        }
    }

    /// The step branch of `OnUpdate`: the step action, picked by where the
    /// dash points relative to the target, and a facing that makes the
    /// side and back steps travel along the dash.
    fn boost_dash_step(&mut self) {
        let flip = self.cur_action() == cmn::FLIP_BOOST_START;
        let mut dir = self.state.dash_dir;
        let side = match self.to_target() {
            None => 0,
            Some(to_target) => {
                if self.target_in_range() || Self::is_undirected_bac(self.state.entry_action) {
                    classify_relative_dir4(dir, to_target)
                } else {
                    Self::direction_of_bac(self.state.entry_action)
                }
            }
        };
        let (step, flip_step) = match side {
            1 => {
                dir = -dir;
                (cmn::STEP_BACK[1], cmn::FLIP_STEPS[1])
            }
            2 => {
                dir = Vec3::new(-dir.z, dir.y, dir.x);
                (cmn::STEP_SIDE2[1], cmn::FLIP_STEPS[3])
            }
            3 => {
                dir = Vec3::new(dir.z, dir.y, -dir.x);
                (cmn::STEP_SIDE3[1], cmn::FLIP_STEPS[2])
            }
            _ => (cmn::STEP_FWD[1], cmn::FLIP_STEPS[0]),
        };
        self.face_dir(dir, true);
        self.set_airborne();
        self.play(if flip { flip_step } else { step });
        self.state.back_dash_timer = None;
    }

    // Guard (0x14012c6a0 / 0x14012c780) ----------------------------------

    fn guard_enter(&mut self) {
        let (start, loop_id, _) = self.guard_ids();
        let fresh = !matches!(
            self.state.prev_id,
            MobStateId::Guard | MobStateId::DamageGuard | MobStateId::JustGuard
        );
        if loop_id != self.cur_action() {
            if self.has_share_action(start) && fresh {
                self.play(start);
            } else {
                self.play(loop_id);
            }
        }
    }

    fn guard_update(&mut self) -> Option<MobStateId> {
        let (start, loop_id, end) = self.guard_ids();
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.can_enter_fall() && !self.held(btn::SKILL_MOD) && !self.held(btn::ULT_MOD) {
            return Some(MobStateId::Fall);
        }
        let cur = self.cur_action();
        let finished = self.mob_action.is_current_anim_finished();
        let held = self.command.is_guard_held();
        if cur == start && finished {
            self.play(loop_id);
        } else if cur == loop_id {
            if !held {
                self.play(end);
            }
        } else if cur == end && finished {
            return Some(self.check_movement_or_idle());
        } else if !(0x36..=0x3b).contains(&cur) && finished {
            self.play(if held { loop_id } else { end });
        }
        None
    }

    // Skill ----------------------------------------------------------------

    /// `MobShareStateSkill` reduced to its exits (the action's cancel
    /// windows, and neutral once the action ends) and the landing of an
    /// attack out of a jump.
    fn skill_update(&mut self, dt: f32) -> Option<MobStateId> {
        if self.dual.blow.is_some() {
            self.command.reset_bcm_state();
        }
        if self.is_jump_moving() {
            self.state.jump.time += dt;
        }
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let landing = self.state.jump.table + jump::LAND;
        if self.state.jump.active && self.cur_action() != landing && self.jump_reached_ground() {
            self.jump_land();
            self.command.reset_bcm_state();
            return None;
        }
        if !self.mob_action.is_active() || self.mob_action.is_finished() {
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // Damage / Guard / Recovery share states ------------------------------

    /// Plays `action_id` if the character's share BAC has it; otherwise stops
    /// the current action so finite reaction states still terminate cleanly
    /// even with minimal synthetic BACs.
    pub(crate) fn play_or_finish(&mut self, action_id: i32) {
        if self.has_share_action(action_id) {
            self.play(action_id);
        } else {
            self.mob_action.stop();
        }
    }

    // Damage (MobShareStateDamage.cpp: 0x140128650 / 0x1401286e0) ---------

    fn damage_enter(&mut self) {
        let bac_id = self.select_damage_bac_id();
        self.play_or_finish(bac_id);
    }

    fn damage_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        None
    }

    /// `MobShareStateDamage::SelectDamageBacId` (`0x140128780`).
    fn select_damage_bac_id(&mut self) -> i32 {
        const FALLBACK: [i32; 36] = [
            0x5d, 0x5f, 0x61, 0x63, 0x65, 0x67, 0x69, 0x6b, 0xe2, 0xe4, 0xe6, 0xe8, 0x6d, 0x6f,
            0x71, 0x73, 0x75, 0x77, 0x79, 0x7b, 0xea, 0xec, 0xee, 0xf0, 0x7d, 0x7f, 0x81, 0x83,
            0x85, 0x87, 0x89, 0x8b, 0xf2, 0xf4, 0xf6, 0xf8,
        ];
        let mut flags = self.damage.last_bdm_flags;
        let back = adjust_damage_reaction_flags(&mut flags, self.facing, self.damage.hit_dir);
        let mut candidates = [0i32; 36];
        let mut count = 0usize;
        let mut push = |id: i32| {
            if count < candidates.len() {
                candidates[count] = id;
                count += 1;
            }
        };
        let zones: [(u32, [i32; 3]); 3] = [
            (0x01, [0x6d, 0x75, 0xea]),
            (0x02, [0x5d, 0x65, 0xe2]),
            (0x04, [0x7d, 0x85, 0xf2]),
        ];
        let sides = [0x08u32, 0x10, 0x20];
        for (zone_bit, bases) in zones {
            if flags & zone_bit == 0 {
                continue;
            }
            for (side_bit, base) in sides.into_iter().zip(bases) {
                if flags & side_bit == 0 {
                    continue;
                }
                if back {
                    push(base + 2);
                }
                if flags & 0x80 != 0 {
                    push(base);
                }
                if flags & 0x100 != 0 {
                    push(base + 4);
                }
                if flags & 0x200 != 0 {
                    push(base + 6);
                }
            }
        }
        let air = i32::from(self.in_air());
        let base = if count > 0 {
            candidates[(self.damage.rng.next_u32() as usize) % count]
        } else {
            FALLBACK[(self.damage.rng.next_u32() as usize) % FALLBACK.len()]
        };
        base + air
    }

    // DamageAir (MobShareStateDamageAir.cpp: 0x140128b20 / 0x140128d50) ---

    fn damage_air_enter(&mut self) {
        const FALLBACK: [i32; 5] = [0xa1, 0xa2, 0xa3, 0xa4, 0xa5];
        let mut flags = self.damage.last_bdm_flags;
        let allow_light =
            adjust_damage_reaction_flags(&mut flags, self.facing, self.damage.hit_dir);
        let mut candidates = [0i32; 4];
        let mut count = 0usize;
        // From the spin into the two of its own.
        let spun = self.state.prev_id == MobStateId::SpinDown;
        if flags & 0x80 != 0 || allow_light {
            candidates[count] = if spun { 0xa4 } else { 0xa1 };
            count += 1;
            if spun {
                candidates[count] = 0xa5;
                count += 1;
                flags &= !0x300;
            }
        }
        if flags & 0x100 != 0 {
            candidates[count] = if spun { 0xa4 } else { 0xa2 };
            count += 1;
        }
        if flags & 0x200 != 0 {
            candidates[count] = if spun { 0xa5 } else { 0xa3 };
            count += 1;
        }
        let bac_id = if count > 0 {
            candidates[(self.damage.rng.next_u32() as usize) % count]
        } else {
            FALLBACK[(self.damage.rng.next_u32() as usize) % FALLBACK.len()]
        };
        self.play_or_finish(bac_id);
        self.set_airborne();
        self.damage.air_vel_applied = false;
        self.damage.air_vel_timer_mode = if self.damage.knockback_delay > 0.0 {
            1
        } else {
            0
        };
    }

    fn damage_air_update(&mut self) -> Option<MobStateId> {
        if !self.damage.air_vel_applied
            && ((self.damage.air_vel_timer_mode == 1 && self.damage.knockback_delay <= 0.0)
                || self.damage.recovery_lock <= 0.0)
        {
            self.damage.air_vel_applied = true;
            self.damage.launch_accel = self.damage.air_saved_accel;
            self.damage.pull_active = false;
        }
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.on_ground() && self.damage.ground_bounce_lock <= 0.0 {
            self.set_grounded();
            if self.can_enter_action() {
                return Some(MobStateId::DownRecovery);
            }
            return Some(if self.damage.last_bdm_flags & hit_flags::NO_BOUNCE != 0 {
                MobStateId::Down
            } else {
                MobStateId::Bound
            });
        }
        if self.can_enter_action() {
            return Some(MobStateId::DownRecovery);
        }
        None
    }

    // DamageGuard (MobShareStateDamageGuard.cpp: 0x140128e80 / 0x140128f50)

    fn damage_guard_enter(&mut self) {
        let mut flags = self.damage.last_bdm_flags;
        adjust_damage_reaction_flags(&mut flags, self.facing, self.damage.hit_dir);
        let mut bac_id = cmn::DAMAGE_GUARD_LIGHT;
        if flags & 0x100 != 0 {
            bac_id = cmn::DAMAGE_GUARD_MED;
        } else if flags & 0x200 != 0 {
            bac_id = cmn::DAMAGE_GUARD_HEAVY;
        }
        bac_id += i32::from(self.in_air());
        self.play_or_finish(bac_id);
    }

    fn damage_guard_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            if self.can_enter_guard() {
                return Some(MobStateId::Guard);
            }
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // JustGuard / JustGuardDamage (MobShareStateJustGuard.cpp) ------------

    fn just_guard_enter(&mut self) {
        self.damage.set_invincible(JUST_GUARD_INVINCIBLE_FRAMES);
        MobStats::add_ki(&mut self.ki, self.max_ki, JUST_GUARD_KI_BONUS);
        let (_, loop_id, _) = self.guard_ids();
        self.play_or_finish(loop_id);
        self.damage.just_guard_freeze = 0x4_0000;
    }

    fn just_guard_update(&mut self, dt: f32) -> Option<MobStateId> {
        const FIXED_FRAMES_PER_SEC: f32 = 3_932_160.0;
        self.damage.just_guard_freeze -= (dt * FIXED_FRAMES_PER_SEC) as i32;
        if self.damage.just_guard_freeze <= 0 {
            if self.can_enter_guard() {
                return Some(MobStateId::Guard);
            }
            return Some(self.check_movement_or_idle());
        }
        None
    }

    fn just_guard_damage_enter(&mut self) {
        self.damage.just_guard_phase = 0;
        self.damage.just_guard_freeze = 0x14_0000;
        self.damage.just_guard_saved_speed = self.mob_action.anim_speed();
        self.mob_action.set_anim_speed(0.0);
    }

    fn just_guard_damage_update(&mut self, dt: f32) -> Option<MobStateId> {
        const FIXED_FRAMES_PER_SEC: f32 = 3_932_160.0;
        match self.damage.just_guard_phase {
            0 => {
                self.damage.just_guard_freeze -= (dt * FIXED_FRAMES_PER_SEC) as i32;
                if self.damage.just_guard_freeze <= 0 {
                    self.mob_action
                        .set_anim_speed(self.damage.just_guard_saved_speed);
                    self.damage.just_guard_phase = 1;
                }
            }
            _ => {
                if self.mob_action.is_current_anim_finished() {
                    return Some(self.check_movement_or_idle());
                }
            }
        }
        None
    }

    // GuardBreak (MobShareStateGuardBreak.cpp: 0x14012caa0) ---------------

    fn guard_break_enter(&mut self) {
        self.stats
            .start_stamina_break(-1.0, &mut self.stamina, self.max_stamina);
        let bac_id = pick(cmn::GUARD_BREAK, self.in_air());
        self.play_or_finish(bac_id);
    }

    fn guard_break_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // YorokeDamage (MobShareStateYorokeDamage.cpp: 0x14013a3e0) -----------

    fn yoroke_damage_enter(&mut self) {
        const FALLBACK: [i32; 20] = [
            0x8d, 0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a,
            0x9b, 0x9c, 0x9d, 0x9e, 0x9f, 0xa0,
        ];
        let mut flags = self.damage.last_bdm_flags;
        let allow_light =
            adjust_damage_reaction_flags(&mut flags, self.facing, self.damage.hit_dir);
        let mut candidates = [0i32; 16];
        let mut count = 0usize;
        let mut push = |id: i32| {
            if count < candidates.len() {
                candidates[count] = id;
                count += 1;
            }
        };
        if flags & 0x01 != 0 {
            if allow_light {
                push(0x97);
            }
            if flags & 0x80 != 0 {
                push(0x95);
            }
            if flags & 0x100 != 0 {
                push(0x99);
            }
            if flags & 0x200 != 0 {
                push(0x9b);
            }
        }
        if flags & 0x02 != 0 {
            if allow_light {
                push(0x8f);
            }
            if flags & 0x80 != 0 {
                push(0x8d);
            }
            if flags & 0x100 != 0 {
                push(0x91);
            }
            if flags & 0x200 != 0 {
                push(0x93);
            }
        }
        if flags & 0x04 != 0 {
            if allow_light {
                push(0x9f);
            }
            if flags & 0x80 != 0 {
                push(0x9d);
            }
        }
        let air = i32::from(self.in_air());
        let bac_id = if count > 0 {
            candidates[(self.damage.rng.next_u32() as usize) % count] + air
        } else {
            FALLBACK[(self.damage.rng.next_u32() as usize) % FALLBACK.len()] + air
        };
        self.play_or_finish(bac_id);
    }

    fn yoroke_damage_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // BlowDown (MobShareStateBlowDown.cpp: 0x140122530 / 0x140122970) -----

    fn blow_down_enter(&mut self) {
        self.damage.air_facing_applied = false;
        self.damage.air_ceiling_clamped = false;
        self.damage.air_ceiling_vel = Vec3::ZERO;
        self.damage.air_ceiling_disp = Vec3::ZERO;

        let mut flags = self.damage.last_bdm_flags;
        let back_hit = adjust_damage_reaction_flags(&mut flags, self.facing, self.damage.hit_dir);
        let bdm_type = self.damage.last_bdm_type;
        let mut bac_id = match bdm_type {
            damage_type::BLOW_A => 0x115 + i32::from(back_hit),
            damage_type::BLOW_B => 0x117 + i32::from(back_hit),
            damage_type::BLOW_C => 0x119 + i32::from(back_hit),
            _ => 0xa8 + i32::from(back_hit),
        };
        if self.damage.last_bdm_launch.length() < 0.05 {
            if back_hit {
                bac_id = if flags & 0x100 != 0 { 0xc6 } else { 0xc5 };
            } else {
                bac_id = if flags & 0x100 != 0 { 0xc4 } else { 0xc3 };
            }
        }
        if self.damage.last_bdm_flags & hit_flags::FORCE_FRONT != 0 {
            bac_id = match bdm_type {
                damage_type::BLOW_A => 0x115,
                damage_type::BLOW_B => 0x117,
                damage_type::BLOW_C => 0x119,
                _ => 0xa8,
            };
        }

        // Heavy stamina break (`damage_type == 0x14`, `MobShareStateBlowDown::OnEnter`).
        if self.state.prev_id != MobStateId::Stun && bdm_type == damage_type::HEAVY_STAMINA_BREAK {
            let pct = if self.max_stamina > 0.0 {
                (self.stamina / self.max_stamina) * 100.0
            } else {
                0.0
            };
            let break_secs = if pct > 25.0 { 4.0 } else { -1.0 };
            self.stats
                .start_stamina_break(break_secs, &mut self.stamina, self.max_stamina);
        }

        self.set_airborne();
        self.play_or_finish(bac_id);
        self.damage.posture = match bac_id {
            0xa8 | 0xc3 | 0xc4 | 0x115 | 0x117 | 0x119 => 1,
            _ => 2,
        };
    }

    fn blow_down_update(&mut self, dt: f32) -> Option<MobStateId> {
        // Nobody gets away while someone can still join in.
        let is_free = !self.is_bound_by_dual();
        if is_free && let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if !self.damage.air_facing_applied && !self.damage.in_hitstop {
            let vel = self.move_velocity;
            let horiz = Vec3::new(vel.x, 0.0, vel.z);
            if horiz.length_squared() > 1e-6 {
                let face = if self.damage.posture == 1 {
                    -horiz
                } else {
                    horiz
                };
                self.face_dir(face, true);
            }
            if vel.y > -0.9 && vel.length() < 0.05 {
                self.move_velocity.y = 0.0;
            }
            self.damage.air_facing_applied = true;
        }

        // Ceiling clamp (`MobShareStateBlowDown::OnUpdate`).
        if self.damage.air_ceiling_clamped && self.damage.air_ceiling_disp.y >= 0.0 {
            let frames = dt * TICK_RATE_HZ;
            let accel = if self.damage.knockback_delay > 0.0 {
                self.damage.air_delay_accel
            } else {
                self.damage.air_saved_accel
            };
            let move_d = self.damage.air_ceiling_vel * frames + accel * (0.5 * frames * frames);
            self.damage.air_ceiling_vel += accel * frames;
            self.damage.air_ceiling_disp += move_d;
        } else if self.damage.knockback_delay > 0.0 {
            self.damage.launch_accel = self.damage.air_delay_accel;
        } else {
            self.damage.launch_accel = self.damage.air_saved_accel;
        }
        if !self.damage.air_ceiling_clamped && self.damage.ceiling_hit {
            self.damage.air_ceiling_vel = self.move_velocity;
            self.move_velocity.y = 0.0;
            self.damage.launch_accel.y = 0.0;
            self.damage.air_ceiling_clamped = true;
        }

        // Ground contact -> DownRecovery (ukemi) or Down / Bound.
        if self.on_ground() && self.damage.ground_bounce_lock <= 0.0 {
            self.set_grounded();
            if is_free && self.can_enter_action() {
                return Some(MobStateId::DownRecovery);
            }
            return Some(if self.damage.last_bdm_flags & hit_flags::NO_BOUNCE != 0 {
                MobStateId::Down
            } else {
                MobStateId::Bound
            });
        }
        if is_free && self.can_enter_action() {
            return Some(MobStateId::DownRecovery);
        }
        // Wall splat -> WallDown.
        if let Some(normal) = self.damage.hit_wall_normal.take() {
            self.face_dir(normal, true);
            return Some(MobStateId::WallDown);
        }

        // The body lies along its flight. Its pitch counts from where it faces, which is back
        // to where it came from, but for the clips that fly face first.
        let along = pitch_of(self.move_velocity);
        let pitch = match self.cur_action() {
            0xa9 | 0x116 | 0x118 => along,
            0x119 | 0x11a => 0.0,
            _ => -along,
        };
        self.set_pitch(pitch, false);
        None
    }

    // SpinDown (MobShareStateSpinDown.cpp: 0x1401356f0 / 0x140135890) -----

    fn spin_down_enter(&mut self) {
        self.damage.air_ceiling_clamped = false;
        self.damage.air_ceiling_vel = Vec3::ZERO;
        self.damage.air_ceiling_disp = Vec3::ZERO;
        self.damage.posture = 1;
        // Faces against the launch direction (`MobSetFaceDir(&negDir, 1)`).
        let neg_dir = -self.damage.hit_dir.normalize_or_zero();
        self.face_dir(neg_dir, true);
        self.pitch_to = 0.0;
        self.set_airborne();
        self.play_or_finish(cmn::SPIN_DOWN);
    }

    fn spin_down_update(&mut self, dt: f32) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        // Ceiling clamp (`MobShareStateSpinDown::OnUpdate`).
        if self.damage.air_ceiling_clamped && self.damage.air_ceiling_disp.y >= 0.0 {
            let frames = dt * TICK_RATE_HZ;
            let accel = if self.damage.knockback_delay > 0.0 {
                self.damage.air_delay_accel
            } else {
                self.damage.air_saved_accel
            };
            let move_d = self.damage.air_ceiling_vel * frames + accel * (0.5 * frames * frames);
            self.damage.air_ceiling_vel += accel * frames;
            self.damage.air_ceiling_disp += move_d;
        } else if self.damage.knockback_delay > 0.0 {
            self.damage.launch_accel = self.damage.air_delay_accel;
        } else {
            self.damage.launch_accel = self.damage.air_saved_accel;
        }
        if !self.damage.air_ceiling_clamped && self.damage.ceiling_hit {
            self.damage.air_ceiling_vel = self.move_velocity;
            self.move_velocity.y = 0.0;
            self.damage.launch_accel.y = 0.0;
            self.damage.air_ceiling_clamped = true;
        }
        // Ground contact -> DownRecovery (ukemi) or Down / Bound.
        if self.on_ground() && self.damage.ground_bounce_lock <= 0.0 {
            self.set_grounded();
            if self.can_enter_action() {
                return Some(MobStateId::DownRecovery);
            }
            return Some(if self.damage.last_bdm_flags & hit_flags::NO_BOUNCE != 0 {
                MobStateId::Down
            } else {
                MobStateId::Bound
            });
        }
        if self.can_enter_action() {
            return Some(MobStateId::DownRecovery);
        }
        None
    }

    // FloatDown (MobShareStateFloatDown.cpp: 0x14012ba20 / 0x14012bba0) ---

    fn float_down_enter(&mut self) {
        self.damage.float_delayed = true;
        self.damage.air_ceiling_clamped = false;
        self.damage.air_ceiling_vel = Vec3::ZERO;
        self.damage.air_ceiling_disp = Vec3::ZERO;

        let mut flags = self.damage.last_bdm_flags;
        self.damage.float_back_hit =
            adjust_damage_reaction_flags(&mut flags, self.facing, self.damage.hit_dir);

        if self.state.prev_id != MobStateId::Stun
            && self.damage.last_bdm_type == damage_type::FLOAT_STAMINA_BREAK
        {
            let pct = if self.max_stamina > 0.0 {
                (self.stamina / self.max_stamina) * 100.0
            } else {
                0.0
            };
            let break_secs = if pct > 25.0 { 4.0 } else { -1.0 };
            self.stats
                .start_stamina_break(break_secs, &mut self.stamina, self.max_stamina);
        }

        self.play_float_action();
        self.set_airborne();
        self.damage.posture = if !self.damage.float_back_hit
            && self.damage.last_bdm_type == damage_type::FLOAT_BACK
        {
            2
        } else {
            1
        };
    }

    fn play_float_action(&mut self) {
        const TABLE: [i32; 12] = [
            0x109, 0x10d, 0x111, 0x10a, 0x10e, 0x112, 0x10b, 0x10f, 0x113, 0x10c, 0x110, 0x114,
        ];
        let base = match self.damage.last_bdm_type {
            damage_type::FLOAT_LOW => Some(0usize),
            damage_type::FLOAT_HIGH | damage_type::FLOAT_STAMINA_BREAK => Some(1),
            damage_type::FLOAT_BACK => Some(2),
            _ => None,
        };
        let bac_id = match base {
            Some(mut idx) => {
                if self.damage.float_back_hit {
                    idx += 6;
                }
                if !self.damage.float_delayed {
                    idx += 3;
                }
                TABLE[idx]
            }
            None => 0x10a,
        };
        self.play_or_finish(bac_id);
    }

    fn float_down_update(&mut self, dt: f32) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let bdm_type = self.damage.last_bdm_type;
        let is_high = matches!(
            bdm_type,
            damage_type::FLOAT_HIGH | damage_type::FLOAT_STAMINA_BREAK
        );
        if self.damage.air_ceiling_clamped && self.damage.air_ceiling_disp.y >= 0.0 {
            let frames = dt * TICK_RATE_HZ;
            let accel = if self.damage.knockback_delay <= 0.0 && !is_high {
                self.damage.air_saved_accel
            } else {
                self.damage.air_delay_accel
            };
            let move_d = self.damage.air_ceiling_vel * frames + accel * (0.5 * frames * frames);
            self.damage.air_ceiling_vel += accel * frames;
            self.damage.air_ceiling_disp += move_d;
        } else if self.damage.knockback_delay > 0.0 {
            self.damage.launch_accel = self.damage.air_delay_accel;
        } else if !is_high {
            self.damage.launch_accel = self.damage.air_saved_accel;
        }
        if !self.damage.air_ceiling_clamped && self.damage.ceiling_hit {
            self.damage.air_ceiling_vel = self.move_velocity;
            self.move_velocity.y = 0.0;
            self.damage.launch_accel.y = 0.0;
            self.damage.air_ceiling_clamped = true;
        }
        if self.damage.float_delayed && self.damage.knockback_delay <= 0.0 {
            self.damage.float_delayed = false;
            self.play_float_action();
        }
        if self.on_ground() && self.damage.ground_bounce_lock <= 0.0 {
            self.set_grounded();
            if self.can_enter_action() {
                return Some(MobStateId::DownRecovery);
            }
            return Some(if self.damage.last_bdm_flags & hit_flags::NO_BOUNCE != 0 {
                MobStateId::Down
            } else {
                MobStateId::Bound
            });
        }
        if self.can_enter_action() {
            return Some(MobStateId::DownRecovery);
        }
        if is_high && self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // WallDown (MobShareStateWallDown.cpp: 0x14013a090 / 0x14013a290) -----

    fn wall_down_enter(&mut self) {
        let bac_id = if self.damage.posture == 1 {
            cmn::WALL_STICK_BACK
        } else {
            let back = -self.facing;
            self.face_dir(back, true);
            cmn::WALL_STICK_FRONT
        };
        // Flips posture when peeling off the wall.
        if self.damage.posture == 1 {
            self.damage.posture = 2;
        } else if self.damage.posture == 2 {
            self.damage.posture = 1;
        }
        self.damage.launch_active = false;
        self.damage.launch_accel = Vec3::ZERO;
        self.move_velocity = Vec3::ZERO;
        self.pitch = 0.0;
        self.pitch_to = 0.0;
        self.play_or_finish(bac_id);
    }

    fn wall_down_update(&mut self, dt: f32) -> Option<MobStateId> {
        let cur = self.cur_action();
        let is_front = matches!(cur, cmn::WALL_STICK_FRONT | cmn::WALL_FALL_FRONT);
        let stick = if is_front {
            cmn::WALL_STICK_FRONT
        } else {
            cmn::WALL_STICK_BACK
        };
        let fall = if is_front {
            cmn::WALL_FALL_FRONT
        } else {
            cmn::WALL_FALL_BACK
        };
        if cur != stick {
            self.state.timer += dt;
        }
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if cur == fall && self.on_ground() {
            self.set_grounded();
            return Some(if self.damage.last_bdm_flags & hit_flags::NO_BOUNCE != 0 {
                MobStateId::Down
            } else {
                MobStateId::Bound
            });
        }
        if cur == stick && self.mob_action.is_current_anim_finished() {
            self.play_or_finish(fall);
        }
        None
    }

    // KuzureDown (MobShareStateKuzureDown.cpp: 0x140130100) ---------------

    fn kuzure_down_enter(&mut self) {
        self.play_or_finish(cmn::KUZURE_DOWN);
    }

    fn kuzure_down_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            self.damage.posture = 2;
            return Some(MobStateId::Down);
        }
        None
    }

    // Bound (MobShareStateBound.cpp: 0x1401247b0 / 0x140124920) -----------

    fn bound_enter(&mut self) {
        let prev = self.state.prev_id;
        let on_back = self.damage.posture == 1;
        let bac_id = if prev == MobStateId::SpinDown {
            0x50
        } else if prev == MobStateId::BlowDown {
            let dir = self.damage.last_bdm_launch.normalize_or_zero();
            if dir.y < -0.98 {
                if on_back { 0x4c } else { 0x4d }
            } else if on_back {
                0x4e
            } else {
                0x4f
            }
        } else if self.damage.last_bdm_flags & 0x400000 != 0 {
            if on_back { 0x4c } else { 0x4d }
        } else if on_back {
            0x4a
        } else {
            0x4b
        };
        self.play_or_finish(bac_id);
        self.damage.launch_active = true;
        self.damage.launch_accel = Vec3::ZERO;
    }

    fn bound_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.can_enter_action() {
            return Some(MobStateId::DownRecovery);
        }
        if self.mob_action.is_current_anim_finished() {
            if self.cur_action() == 0x4e {
                self.damage.posture = 2;
            }
            return Some(MobStateId::Down);
        }
        self.move_velocity.y = 0.0;
        self.move_velocity *= 0.9;
        None
    }

    // Down (MobShareStateDown.cpp: 0x1401295b0 / 0x140129670) -------------

    fn down_enter(&mut self) {
        const TABLE: [i32; 12] = [
            0x51, 0x52, 0xc8, 0xc9, 0x2ee, 0x2ef, 0xdc, 0xdd, 0xde, 0xdf, 0x2f0, 0x2f1,
        ];
        let mut idx = usize::from(self.damage.posture == 2);
        if self.in_air() {
            idx += 2;
        } else if self.damage.last_bdm_flags & hit_flags::NO_BOUNCE != 0 {
            idx += 4;
        }
        if self.gets_up() {
            idx += 6;
        }
        let bac_id = TABLE[idx];
        self.damage.launch_active = false;
        self.damage.push_active = false;
        self.move_velocity = Vec3::ZERO;
        self.play_or_finish(bac_id);
        self.state.timer = 1.0 / 6.0;
    }

    fn down_update(&mut self, dt: f32) -> Option<MobStateId> {
        if self.stats.ko && !self.gets_up() {
            return Some(MobStateId::Dead);
        }
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.damage.down_lock <= 0.0 {
            if self.can_enter_action() {
                return Some(MobStateId::DownRecovery);
            }
            if self.state.timer <= 0.0 {
                return Some(MobStateId::Wakeup);
            }
        }
        self.state.timer = (self.state.timer - dt).max(0.0);
        None
    }

    // Wakeup (MobShareStateWakeup.cpp: 0x140139c40 / 0x140139dc0) ---------

    fn wakeup_enter(&mut self) {
        let on_back = self.damage.posture == 1;
        let bac_id = match (on_back, self.in_air()) {
            (true, false) => 0x53,
            (true, true) => 0xca,
            (false, false) => 0x54,
            (false, true) => 0xcb,
        };
        self.play_or_finish(bac_id);
    }

    fn wakeup_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            if self.gets_up() {
                self.revive();
                // `MobExBehaviorDefault::vf09` (0x1400be0f0).
                return Some(if self.perks.gets_up {
                    MobStateId::Stun
                } else {
                    MobStateId::Recovery
                });
            }
            if self.damage.last_bdm_type == damage_type::HEAVY_STAMINA_BREAK
                || self.statuses.is_stunned()
            {
                return Some(MobStateId::Stun);
            }
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // DownRecovery (MobShareStateDownRecovery.cpp: 0x140129760) -----------

    fn down_recovery_enter(&mut self) {
        let input = self.move_input_dir();
        let tilted = input.length_squared() >= RUN_TILT;
        let bac = if !tilted {
            if self.command.is_boost_held() {
                cmn::RECOVER_BUTTON
            } else if self.in_air() {
                if self.damage.posture == 2 {
                    let back = -self.facing;
                    self.face_dir(back, false);
                    cmn::RECOVER_AIR_FACE_DOWN
                } else {
                    cmn::RECOVER_AIR
                }
            } else {
                cmn::RECOVER_STAND
            }
        } else {
            let mut ref_dir = self.facing;
            if self.cur_action() != 0x112 && self.damage.posture == 2 {
                ref_dir = -ref_dir;
            }
            match classify_relative_dir4(ref_dir, input) {
                1 => {
                    if self.altitude() < 0.2 {
                        cmn::RECOVER_BACK
                    } else {
                        cmn::RECOVER_BACK_HIGH
                    }
                }
                2 => cmn::RECOVER_RIGHT,
                3 => cmn::RECOVER_LEFT,
                _ => cmn::RECOVER_FRONT,
            }
        };

        match bac {
            cmn::RECOVER_FRONT => self.face_dir(input, true),
            cmn::RECOVER_BACK => self.face_dir(-input, true),
            cmn::RECOVER_LEFT => self.face_dir(rotate_y(input, FRAC_PI_2), true),
            cmn::RECOVER_RIGHT => self.face_dir(rotate_y(input, -FRAC_PI_2), true),
            _ => {}
        }

        self.damage.launch_active = false;
        self.damage.push_active = false;

        if matches!(bac, cmn::RECOVER_AIR | cmn::RECOVER_AIR_FACE_DOWN) {
            self.set_airborne();
            self.move_velocity *= 0.8;
        } else if self.altitude() < LOW_ALTITUDE {
            self.set_grounded();
        }
        self.play_or_finish(bac);
    }

    fn down_recovery_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        let cur = self.cur_action();
        if !matches!(cur, cmn::RECOVER_AIR | cmn::RECOVER_AIR_FACE_DOWN)
            && self.altitude() < LOW_ALTITUDE
        {
            self.pitch = 0.0;
            self.pitch_to = 0.0;
            self.set_grounded();
        }
        None
    }

    // LockSkill / LockSkillDamage (MobShareStateLockSkill.cpp) ------------

    fn lock_skill_enter(&mut self) {
        self.grab.clear_step();
        self.grab.stun_frames = -1.0;
        self.grab.apply_stun = false;
        let action = self.grab.attacker_action;
        if action >= 0 {
            self.start_action(action);
        }
    }

    fn lock_skill_damage_enter(&mut self) {
        self.grab.clear_step();
        self.grab.released = false;
        self.grab.lock_time = 0.0;
        self.grab.stun_set = false;
        self.grab.stun_applied = false;
        self.grab.stun_frames = -1.0;
        self.grab.apply_stun = false;
        let action = self.grab.victim_action;
        if action >= 0 {
            self.start_action(action);
        }
    }

    /// `UpdateLockSteps` (`MobShareStateLockSkill.cpp:276..328`): advances
    /// linked grab actions via `ThrowHandler` completion conditions.
    fn update_lock_steps(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let mut flags = self.grab.step_flags;
        if flags & grab_step::END_MASK == 0 {
            flags |= grab_step::END_ACTION;
        }
        let done =
            if flags & grab_step::END_ACTION != 0 && self.mob_action.is_current_anim_finished() {
                grab_step::END_ACTION
            } else if flags & grab_step::END_LANDED != 0
                && self.on_ground()
                && self.damage.ground_bounce_lock <= 0.0
            {
                grab_step::END_LANDED
            } else if flags & grab_step::END_VICTIM_LANDED != 0 && self.grab.partner_landed {
                grab_step::END_VICTIM_LANDED
            } else {
                0
            };
        if done == 0 {
            return None;
        }
        if done & (grab_step::END_LANDED | grab_step::END_VICTIM_LANDED) != 0 {
            self.set_grounded();
        }
        if flags & grab_step::TURN_AROUND != 0 {
            let back = -self.facing;
            self.face_dir(back, true);
        }
        if flags & grab_step::READY1 != 0 {
            self.damage.posture = 1;
        } else if flags & grab_step::READY2 != 0 {
            self.damage.posture = 2;
        }
        let next_bac = self.grab.next_action;
        let end = self.grab.end_state;
        if next_bac < 0 {
            return Some(match end {
                grab_end::BOUND => MobStateId::Bound,
                grab_end::DOWN => MobStateId::Down,
                _ => {
                    if self.stats.ko {
                        if self.in_air() {
                            MobStateId::BlowDown
                        } else {
                            MobStateId::KuzureDown
                        }
                    } else {
                        MobStateId::Fw
                    }
                }
            });
        }
        self.grab.clear_step();
        self.start_action(next_bac);
        None
    }

    fn lock_skill_update(&mut self) -> Option<MobStateId> {
        let next = self.update_lock_steps();
        if !self.grab.partner_alive {
            return Some(MobStateId::DownRecovery);
        }
        if !self.mob_action.is_active() {
            return Some(MobStateId::DownRecovery);
        }
        next
    }

    fn lock_skill_damage_update(&mut self, dt: f32) -> Option<MobStateId> {
        let next = self.update_lock_steps();
        if !self.grab.partner_alive {
            self.facing = self.grab.start_dir;
            self.turn = 0.0;
            self.grab.released = true;
            return Some(MobStateId::DownRecovery);
        }
        if self.grab.next_action < 0 {
            if !self.grab.stun_applied || self.grab.apply_stun {
                if !self.grab.stun_set {
                    self.damage.recovery_lock = 60.0;
                    self.grab.stun_set = true;
                }
                if self.grab.stun_frames >= 0.0 {
                    self.damage.recovery_lock = self.grab.stun_frames;
                    self.grab.stun_applied = true;
                }
                self.grab.apply_stun = false;
            }
            self.grab.released = true;
            if self.can_enter_action() {
                return Some(MobStateId::DownRecovery);
            }
        } else {
            if !self.grab.stun_applied || self.grab.apply_stun {
                if self.grab.stun_frames >= 0.0 {
                    self.damage.recovery_lock = self.grab.stun_frames;
                    self.grab.stun_applied = true;
                }
                self.grab.apply_stun = false;
            }
            if self.grab.stun_applied {
                self.grab.released = true;
                if self.can_enter_action() {
                    return Some(MobStateId::DownRecovery);
                }
            }
        }
        self.grab.lock_time += dt * TICK_RATE_HZ;
        if !self.mob_action.is_active() {
            self.grab.released = true;
            return Some(MobStateId::DownRecovery);
        }
        if next.is_some() {
            self.grab.released = true;
        }
        next
    }

    // DUAL ultimates (MobShareStateCombiStarter.cpp, MobShareStateCombiActivation.cpp)

    fn leave_dual(&mut self) {
        if self.state.id.is_dual_attack() {
            self.chara_collision = true;
            if self.mob_action.is_borrowing_bac() {
                self.borrow_bac(None);
            }
        }
        // What the computer has in mind outlasts its state.
        self.dual = self.dual.without_state();
    }

    /// Charges once the blow has played out, and ends that when nobody came.
    fn dual_starter_wait_update(&mut self) -> Option<MobStateId> {
        let waits = self.cur_action() == dual::WAIT_ACTION;
        let is_done = self.mob_action.is_current_anim_finished();
        if !waits {
            if self.dual.is_over || is_done || self.state.prev_id != MobStateId::Skill {
                self.play_or_finish(dual::WAIT_ACTION);
                if !self.mob_action.is_active() {
                    return self.dual.is_over.then(|| self.check_movement_or_idle());
                }
            }
        } else if self.dual.is_over {
            if self.mob_action.hold_loop_start().is_some() {
                self.mob_action.end_hold_loop();
            } else if is_done {
                return Some(self.check_movement_or_idle());
            }
        }
        None
    }

    fn dual_wait_enter(&mut self) {
        self.chara_collision = false;
        if self.cur_action() != dual::WAIT_ACTION {
            self.play_or_finish(dual::WAIT_ACTION);
        }
    }

    fn dual_wait_update(&mut self) -> Option<MobStateId> {
        self.dual.is_over.then(|| self.check_movement_or_idle())
    }

    fn dual_attack_update(&mut self) -> Option<MobStateId> {
        if self.dual.is_over {
            return Some(self.check_movement_or_idle());
        }
        if self.dual.started {
            return self.update_dual_steps();
        }
        if self.dual.called {
            self.dual.started = true;
            self.start_dual_action(self.dual.action.into());
        }
        None
    }

    fn dual_target_enter(&mut self) {
        self.chara_collision = false;
        self.set_airborne();
        self.set_pitch(0.0, true);
        self.start_dual_action(self.dual.action.into());
    }

    fn dual_flight_update(&mut self) -> Option<MobStateId> {
        if self.dual.is_over {
            return Some(self.check_movement_or_idle());
        }
        if let Some(normal) = self.damage.hit_wall_normal.take() {
            self.face_dir(normal, true);
            return Some(MobStateId::WallDown);
        }
        self.fly_to_place();
        None
    }

    fn dual_target_update(&mut self) -> Option<MobStateId> {
        if self.dual.is_over {
            return Some(self.check_movement_or_idle());
        }
        if let Some(next) = self.update_dual_steps() {
            return Some(next);
        }
        if !self.dual.has_waited {
            self.damage.recovery_lock = dual::TARGET_WAIT;
            self.dual.has_waited = true;
        }
        if let Some(frames) = self.dual.wait.take() {
            self.damage.recovery_lock = frames.max(0.0);
        }
        self.dual.is_open = self.damage.recovery_lock <= 0.0;
        self.can_enter_action().then_some(MobStateId::DownRecovery)
    }

    // Stun (MobShareStateStun.cpp: 0x140136e20 / 0x140136ed0) -------------

    fn stun_enter(&mut self) {
        self.damage.stun_duration_frames = self.statuses.stun_frames();
        let bac_id = pick(cmn::STUN_START, self.in_air());
        self.play_or_finish(bac_id);
    }

    fn stun_update(&mut self, dt: f32) -> Option<MobStateId> {
        let air = self.in_air();
        let start_bac = pick(cmn::STUN_START, air);
        let loop_bac = pick(cmn::STUN_LOOP, air);
        let end_bac = pick(cmn::STUN_END, air);
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let cur = self.cur_action();
        if cur == start_bac {
            if self.mob_action.is_current_anim_finished() {
                self.play_or_finish(loop_bac);
            }
        } else if cur == loop_bac {
            if self.state.timer * TICK_RATE_HZ >= self.damage.stun_duration_frames {
                self.play_or_finish(end_bac);
            }
            self.state.timer += dt;
        } else if cur == end_bac {
            if self.mob_action.is_current_anim_finished() {
                return Some(self.check_movement_or_idle());
            }
        } else {
            return Some(self.check_movement_or_idle());
        }
        None
    }

    // Recovery (MobShareStateRecovery.cpp: 0x140131c00 / 0x140131c60) -----

    fn recovery_update(&mut self, dt: f32) -> Option<MobStateId> {
        let air = self.in_air();
        let [start, rest, end] =
            [cmn::REST_START, cmn::REST_LOOP, cmn::REST_END].map(|pair| pick(pair, air));
        let cur = self.cur_action();
        let is_over = self.mob_action.is_current_anim_finished();
        if cur == end {
            return is_over.then(|| self.check_movement_or_idle());
        } else if cur == start && is_over {
            self.play_or_finish(rest);
        } else if cur == rest && self.state.timer * TICK_RATE_HZ >= REST_FRAMES {
            self.play_or_finish(end);
        } else if cur != start && cur != rest {
            // It went from the ground to the air, or back.
            return Some(self.check_movement_or_idle());
        }
        self.state.timer += dt;
        None
    }

    // Dead (MobShareStateDead.cpp: 0x140128fe0) ---------------------------

    fn dead_enter(&mut self) {
        self.stats.ko = true;
        self.damage.reset_reaction_physics();
        self.move_velocity = Vec3::ZERO;
        self.velocity = Vec3::ZERO;
    }

    /// `Mob`'s own rule for idle and movement: in the air and not climbing,
    /// the body stays just off the floor.
    pub(crate) fn keep_off_floor(&mut self) {
        // Within ground contact, so that free movement lands.
        const HOVER: f32 = GROUND_CONTACT - 0.001;
        /// How high the user of Power Pole Pro is.
        const ON_POLE: f32 = 0.8;
        let is_on_pole = self.is_on_pole();
        self.airborne |= is_on_pole;
        let hover = if is_on_pole { ON_POLE } else { HOVER };
        if (self.state.id == MobStateId::Run || is_on_pole)
            && self.in_air()
            && !self.no_footing
            && self.velocity.y <= 0.0
            && self.altitude() < hover
        {
            self.position.y = self.floor + FIGHTER_HALF_HEIGHT + hover;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::FIXED_DT;
    use crate::command::FlickAssist;
    use crate::fighter::Team;
    use crate::input::PlayerInput;
    use crate::mob_move::LockTarget;
    use crate::pad::PadLayout;
    use crate::scenario::demo_bac_set;
    use crate::terrain::Terrain;

    /// A fighter on flat ground with the demo `CMN.bac`, reading BCM bits
    /// straight from the input.
    fn fighter() -> Fighter {
        let mut f = Fighter::new(0, "test", Team::Alpha, Vec3::Y * FIGHTER_HALF_HEIGHT);
        f.set_bac(Arc::new(demo_bac_set()));
        f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        f
    }

    fn tick(f: &mut Fighter, buttons: u32, stick_y: i8, target: Option<LockTarget>) {
        let input = PlayerInput {
            buttons,
            stick_y,
            ..Default::default()
        };
        step(f, &input, target);
    }

    fn step(f: &mut Fighter, input: &PlayerInput, target: Option<LockTarget>) {
        f.update_command(input, target);
        let from = f.position;
        f.apply_input(FIXED_DT);
        f.constrain(from, &Terrain::flat(0.0), 1000.0, 100.0);
    }

    fn at(x: f32, z: f32) -> Option<LockTarget> {
        Some(Vec3::new(x, FIGHTER_HALF_HEIGHT, z).into())
    }

    fn ticks(f: &mut Fighter, n: usize, buttons: u32, stick_y: i8) {
        for _ in 0..n {
            tick(f, buttons, stick_y, None);
        }
    }

    /// A level floor of this layer and material.
    fn floor_of(layer: u32, material: u32) -> Terrain {
        let quad = crate::stage_mesh::tests::quad(
            Vec3::new(-50.0, 0.0, -50.0),
            Vec3::Z * 100.0,
            Vec3::X * 100.0,
        );
        let quad = quad.map(|t| (t, layer, material));
        Terrain::Mesh(crate::stage_mesh::StageMesh::with_materials(quad).unwrap())
    }

    #[test]
    fn some_commands_only_follow_a_dodge() {
        let sway = MobStateId::SwayAvater as i32;
        assert!(activator_state_allows(0x1000, sway, cmn::SWAY[0][0]));
        assert!(!activator_state_allows(0x1000, 1, 0));
    }

    #[test]
    fn hovers_on_an_invisible_floor() {
        use toki_formats::collision::layer;
        let run = |floor: &Terrain, buttons: &[(usize, u32, i8)]| {
            let mut f = fighter();
            f.facing = Vec3::Z;
            for &(n, buttons, stick_y) in buttons {
                for _ in 0..n {
                    let input = PlayerInput {
                        buttons,
                        stick_y,
                        ..Default::default()
                    };
                    f.update_command(&input, None);
                    let from = f.position;
                    f.apply_input(FIXED_DT);
                    f.constrain(from, floor, 1000.0, 100.0);
                }
            }
            f
        };
        let (rock, void) = (
            floor_of(layer::GROUND, 4),
            floor_of(layer::INVISIBLE_WALL, 16),
        );
        let idle = &[(20, 0, 0)][..];
        let up_and_down = &[
            (60, btn::JUMP | btn::ASCEND, 0),
            (240, btn::DESCEND, 0),
            (60, 0, 0),
        ][..];
        let forward = &[(20, 0, 0), (30, 0, 127)][..];
        for (inputs, on_foot, hovering) in [
            (idle, cmn::IDLE_GROUND, cmn::IDLE_AIR),
            (up_and_down, cmn::IDLE_GROUND, cmn::IDLE_AIR),
            (forward, cmn::MOVE_GROUND, cmn::MOVE_AIR),
        ] {
            let f = run(&rock, inputs);
            assert_eq!((f.cur_action(), f.in_air()), (on_foot, false));
            let f = run(&void, inputs);
            assert_eq!((f.cur_action(), f.in_air()), (hovering, true));
            assert!(f.altitude() <= GROUND_CONTACT, "it touches the floor");
        }
        // Up from there is a rise, not a jump.
        let f = run(&void, &[(20, 0, 0), (3, btn::JUMP | btn::ASCEND, 0)]);
        assert_eq!(f.state.id, MobStateId::Rise);
    }

    /// The World Tournament Stage: a ring with its top at 0 in grass at -1.5.
    #[test]
    fn floats_over_the_grass_around_a_ring() {
        use crate::stage_mesh::{StageMesh, tests::quad};
        use toki_formats::collision::layer;
        let square = |half: f32, y: f32, material| {
            let corner = Vec3::new(-half, y, -half);
            quad(corner, Vec3::Z * 2.0 * half, Vec3::X * 2.0 * half)
                .map(|t| (t, layer::GROUND, material))
        };
        let stage = |ring_out| {
            let parts = square(17.5, 0.0, 3)
                .into_iter()
                .chain(square(42.0, -1.5, 1));
            Terrain::Mesh(
                StageMesh::with_materials(parts)
                    .unwrap()
                    .with_ring_out(ring_out),
            )
        };
        let run = |stage: &Terrain, ticks: &[(usize, i8)]| {
            let mut f = fighter();
            f.facing = Vec3::Z;
            f.position.z = 16.0;
            for &(n, stick_y) in ticks {
                for _ in 0..n {
                    let input = PlayerInput {
                        stick_y,
                        ..Default::default()
                    };
                    f.update_command(&input, None);
                    let from = f.position;
                    f.apply_input(FIXED_DT);
                    f.constrain(from, stage, 1000.0, 100.0);
                }
            }
            f
        };
        let f = run(&stage(true), &[(20, 0)]);
        assert_eq!((f.cur_action(), f.in_air()), (cmn::IDLE_GROUND, false));
        assert_eq!(f.feet().y, 0.0, "on the ring");

        // Off the ring and then down as far as it goes.
        let settle = |stage: &Terrain| {
            let mut f = run(stage, &[(60, 127), (30, 0)]);
            assert!(f.feet().z > 18.0, "{}", f.position);
            for _ in 0..240 {
                let from = f.position;
                let input = PlayerInput {
                    buttons: btn::DESCEND,
                    ..Default::default()
                };
                f.update_command(&input, None);
                f.apply_input(FIXED_DT);
                f.constrain(from, stage, 1000.0, 100.0);
            }
            for _ in 0..60 {
                let from = f.position;
                f.update_command(&PlayerInput::default(), None);
                f.apply_input(FIXED_DT);
                f.constrain(from, stage, 1000.0, 100.0);
            }
            f
        };
        let f = settle(&stage(true));
        assert_eq!((f.cur_action(), f.in_air()), (cmn::IDLE_AIR, true));
        assert!((-1.0..-0.8).contains(&f.feet().y), "{}", f.feet().y);
        assert!(stage(true).is_out_of_ring(f.feet(), f.body));
        let f = settle(&stage(false));
        assert_eq!((f.cur_action(), f.in_air()), (cmn::IDLE_GROUND, false));
        assert_eq!(f.feet().y, -1.5, "other stages have no such rule");
    }

    #[test]
    fn lies_and_gets_up_afloat_on_an_invisible_floor() {
        let mut f = fighter();
        f.no_footing = true;
        f.damage.posture = 1;
        // The landing puts it on the ground for the moment.
        f.set_grounded();
        f.change_state(MobStateId::Down);
        assert_eq!((f.cur_action(), f.in_air()), (0xc8, true));
        f.change_state(MobStateId::Wakeup);
        assert_eq!(f.cur_action(), 0xca);
    }

    #[test]
    fn idles_ready_to_shoot_from_the_fifth_frame() {
        let mut f = fighter();
        f.facing = Vec3::Z;
        ticks(&mut f, 3, 0, 0);
        assert_eq!(f.state.id, MobStateId::Fw);
        let starts = f.mob_action.starts();
        ticks(&mut f, 4, 0, 0);
        assert_eq!(f.state.id, MobStateId::ShootingFw);
        assert_eq!(f.mob_action.starts(), starts, "the idle goes on");
        // With a target it stays so, also after a run.
        for _ in 0..12 {
            tick(&mut f, 0, 0, at(0.0, 20.0));
        }
        ticks_at(&mut f, 10, 127, at(0.0, 20.0));
        assert_eq!(f.state.id, MobStateId::Run);
        ticks_at(&mut f, 1, 0, at(0.0, 20.0));
        assert!(f.state.id.is_idle());
        ticks_at(&mut f, 1, 0, at(0.0, 20.0));
        assert_eq!(f.state.id, MobStateId::ShootingFw);
    }

    #[test]
    fn idle_in_the_air_does_not_follow_the_targets_height() {
        let mut f = fighter();
        f.position.y += 10.0;
        f.airborne = true;
        f.facing = Vec3::Z;
        for _ in 0..12 {
            tick(&mut f, 0, 0, at(0.0, 20.0));
        }
        let mut above = at(0.0, 20.0);
        if let Some(t) = &mut above {
            t.position.y += 40.0;
            t.center.y += 40.0;
        }
        for _ in 0..60 {
            tick(&mut f, 0, 0, above);
        }
        assert_eq!(f.state.id, MobStateId::ShootingFw);
        assert_eq!(f.pitch_to, 0.0);
    }

    #[test]
    fn a_launch_leaves_the_ground_before_it_moves() {
        let mut f = fighter();
        f.airborne = true;
        assert!(f.on_ground());
        f.move_velocity = Vec3::Y * 0.1;
        assert!(!f.on_ground());
        f.move_velocity = Vec3::Y * -0.1;
        assert!(f.on_ground());
    }

    #[test]
    fn a_thrown_body_lies_along_its_flight() {
        let mut f = fighter();
        f.airborne = true;
        f.move_velocity = Vec3::new(0.0, 0.1, -0.2);
        let along = pitch_of(f.move_velocity);
        assert!(along != 0.0);
        f.blow_down_update(FIXED_DT);
        assert_eq!(f.pitch_to, -along);
    }

    #[test]
    fn idle_then_run_along_the_stick() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        assert!(f.state.id.is_idle());
        assert_eq!(f.cur_action(), cmn::IDLE_GROUND);
        let start = f.position;
        ticks(&mut f, 30, 0, 127);
        assert_eq!(f.state.id, MobStateId::Run);
        assert_eq!(f.cur_action(), cmn::MOVE_GROUND);
        // Stick up is world +Z at camera yaw 0; the run turns to it and its
        // root motion carries the body that way.
        assert!(f.facing.z > 0.9, "facing {}", f.facing);
        assert!(f.position.z - start.z > 2.0, "moved {}", f.position - start);
        ticks(&mut f, 2, 0, 0);
        assert!(f.state.id.is_idle());
    }

    #[test]
    fn locked_on_flight_moves_along_the_stick() {
        let mut f = fighter();
        f.facing = Vec3::Z;
        let target = at(0.0, 4.0);
        let input = PlayerInput {
            stick_x: 127,
            ..Default::default()
        };
        let start = f.position;
        for _ in 0..6 {
            step(&mut f, &input, target);
        }
        assert_eq!(f.state.id, MobStateId::Run);
        assert_eq!(f.cur_action(), cmn::STRAFE[2]);
        assert!(f.in_air() && f.strafing);
        assert!(f.facing.z > 0.8, "faces the target: {}", f.facing);
        let moved = f.position - start;
        assert!(moved.x > 0.8 && moved.z.abs() < 0.3, "moved {moved}");
    }

    #[test]
    fn flight_around_a_target_has_the_fighters_own_speed_and_slow_blend() {
        use toki_formats::bac::{BacItemHeader, BacMovement, BacTypeItems};
        // The demo flies by root motion; the game by movement items.
        let mut set = demo_bac_set();
        let mut cmn = crate::scenario::demo_cmn_bac();
        for (id, entry) in cmn.entries.iter_mut().enumerate() {
            entry
                .types
                .retain(|t| !matches!(t, BacTypeItems::Movement(_)));
            if cmn::STRAFE.contains(&(id as i32)) {
                entry.types.push(BacTypeItems::Movement(vec![BacMovement {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 255,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    flags: 0x14,
                    vel: [0.0, 0.0, -0.3],
                    accel: [0.0; 3],
                }]));
            }
        }
        set.slots[crate::mob_action::slot::CMN] = Some(cmn);
        set.cmn_anims = None;
        let set = Arc::new(set);
        let input = PlayerInput {
            stick_x: 127,
            ..Default::default()
        };
        let moved = |air_speed: f32| {
            let mut f = fighter();
            f.set_bac(Arc::clone(&set));
            f.facing = Vec3::Z;
            f.stats.air_speed = air_speed;
            for _ in 0..10 {
                step(&mut f, &input, at(0.0, 4.0));
            }
            let from = f.position;
            step(&mut f, &input, at(0.0, 4.0));
            assert!(f.in_air() && f.strafing);
            (f.position - from).length()
        };
        assert!((moved(1.0) - 0.3).abs() < 1e-3);
        assert!((moved(0.8) - 0.24).abs() < 1e-3);

        // Another direction on the way blends in over 20 frames.
        let mut f = fighter();
        f.facing = Vec3::Z;
        for _ in 0..20 {
            step(&mut f, &input, at(0.0, 4.0));
        }
        let back = PlayerInput {
            stick_x: -127,
            ..Default::default()
        };
        let from = f.cur_action();
        while f.cur_action() == from {
            step(&mut f, &back, at(0.0, 4.0));
        }
        assert!(f.mob_action.blend_weight() <= 2.0 * RUN_TURN_BLEND);
    }

    #[test]
    fn running_leans_into_a_turn() {
        let mut f = fighter();
        ticks(&mut f, 60, 0, 127);
        assert_eq!(f.lean, 0.0);
        let side = f.facing.cross(Vec3::Y);
        f.face_dir(side, false);
        let turn = f.turn;
        f.ease_facing();
        // A quarter of the way to the most that running allows.
        assert!((f.lean - turn.signum() * RUN_LEAN_GROUND * 0.25).abs() < 1e-5);
        for _ in 0..60 {
            f.ease_facing();
        }
        assert!(f.lean.abs() < 1e-3);
    }

    #[test]
    fn a_far_target_leaves_the_fighter_on_the_ground() {
        let mut f = fighter();
        let input = PlayerInput {
            stick_x: 127,
            ..Default::default()
        };
        for _ in 0..30 {
            step(&mut f, &input, at(0.0, 40.0));
        }
        assert_eq!(f.cur_action(), cmn::MOVE_GROUND);
        assert!(!f.in_air() && !f.strafing);
        assert!(f.facing.x > 0.9, "faces where it runs: {}", f.facing);
    }

    #[test]
    fn bcm_activator_states_follow_the_exe() {
        let fw = MobStateId::Fw as i32;
        let boost = MobStateId::BoostDash as i32;
        assert!(activator_state_allows(0, fw, 0));
        assert!(activator_state_allows(0x1, fw, 0));
        // Guarding while the target attacks (Goku's guard counters).
        assert!(!activator_state_allows(0x88, fw, 0));
        assert!(activator_state_allows(0x88, MobStateId::Guard as i32, 0x37));
        assert!(activator_state_allows(0x100, boost, cmn::STEP_FWD[1]));
        assert!(!activator_state_allows(0x100, boost, cmn::BOOST_LOOP));
        // Attacks out of a dash need the dash itself, not its start or stop.
        assert!(activator_state_allows(0x4, boost, cmn::BOOST_LOOP));
        assert!(!activator_state_allows(0x4, boost, cmn::BOOST_START));
        // Jump attacks: once off the ground, on the spot or on the move.
        let jump = MobStateId::Jump as i32;
        assert!(!activator_state_allows(0x60, jump, cmn::JUMP));
        assert!(activator_state_allows(0x20, jump, cmn::JUMP + 1));
        assert!(!activator_state_allows(0x40, jump, cmn::JUMP + 1));
        assert!(activator_state_allows(0x40, jump, cmn::JUMP + 7));
    }

    #[test]
    fn bcm_activator_conditions_follow_the_exe() {
        let at = |z| ActivatorContext {
            airborne: false,
            touches_ground: true,
            to_target: Some(Vec3::new(0.0, 0.0, z)),
            near: 4.5,
            contact: 1.75,
            looping: false,
            hit_landed: false,
            hit_guarded: false,
            target_air_damage: false,
            target_health: Some(0.5),
            target_sealed: false,
            is_used: false,
            stamina_broken: false,
            hit_by_skill: false,
            shot_near: false,
            shot_caught: false,
            shot_met_ground: false,
            blow_caught: false,
            can_answer: false,
            shot_live: false,
            ki_blast_ready: false,
            form: FormContext::default(),
        };
        let (touching, near, far) = (at(1.0), at(3.0), at(30.0));
        assert!(activator_conditions_allow(0, &far));
        assert!(activator_conditions_allow(0x20, &near));
        assert!(!activator_conditions_allow(0x20, &far));
        assert!(activator_conditions_allow(0x40, &far));
        assert!(!activator_conditions_allow(0x40, &near));
        assert!(activator_conditions_allow(0x80000, &touching));
        assert!(!activator_conditions_allow(0x80000, &near));
        // Transformed-only entries never fire for a base-form fighter.
        assert!(!activator_conditions_allow(0x100, &near));
        assert!(activator_conditions_allow(0xc00, &near));
        assert!(!activator_conditions_allow(0x2, &near));
        // Hit / block / air-damage / stamina-broken conditions.
        assert!(!activator_conditions_allow(0x8, &near));
        assert!(!activator_conditions_allow(0x10, &near));
        assert!(!activator_conditions_allow(0x18, &near));
        let mut hit_ctx = at(3.0);
        hit_ctx.hit_landed = true;
        assert!(activator_conditions_allow(0x8, &hit_ctx));
        assert!(!activator_conditions_allow(0x10, &hit_ctx));
        assert!(activator_conditions_allow(0x18, &hit_ctx));
        // Feet on the ground.
        assert!(activator_conditions_allow(0x4_0004, &near));
        let mut high_ctx = at(3.0);
        high_ctx.touches_ground = false;
        assert!(!activator_conditions_allow(0x4, &high_ctx));
        assert!(!activator_conditions_allow(0x4_0000, &high_ctx));
        // Once only, and against a target that is almost beaten.
        assert!(activator_conditions_allow(0x1000_0000, &near));
        assert!(!activator_conditions_allow(0x2000_0000, &near));
        let mut weak_ctx = at(3.0);
        weak_ctx.target_health = Some(0.25);
        assert!(activator_conditions_allow(0x3000_0000, &weak_ctx));
        weak_ctx.is_used = true;
        assert!(!activator_conditions_allow(0x3000_0000, &weak_ctx));
        // Against a target with a sealed awoken skill.
        assert!(!activator_conditions_allow(0x8000_0c00, &near));
        let mut sealed_ctx = at(3.0);
        sealed_ctx.target_sealed = true;
        assert!(activator_conditions_allow(0x8000_0c00, &sealed_ctx));
        assert!(!activator_conditions_allow(0x8010_0c00, &sealed_ctx));
        sealed_ctx.target_air_damage = true;
        assert!(activator_conditions_allow(0x8010_0c00, &sealed_ctx));
        // Hits of the skill in use.
        assert!(!activator_conditions_allow(0x4000_0018, &near));
        assert!(!activator_conditions_allow(0x4000_0018, &hit_ctx));
        hit_ctx.hit_by_skill = true;
        assert!(activator_conditions_allow(0x4000_0018, &hit_ctx));
        // Projectiles.
        let mut shot_ctx = at(3.0);
        for bit in [0x200, 0x20000, 0x1000000, 0x8] {
            assert!(!activator_conditions_allow(bit, &shot_ctx));
        }
        shot_ctx.ki_blast_ready = true;
        shot_ctx.shot_caught = true;
        shot_ctx.shot_live = true;
        shot_ctx.shot_near = true;
        for bit in [0x200, 0x20000, 0x1000000, 0x8] {
            assert!(activator_conditions_allow(bit, &shot_ctx));
        }
        // Counters.
        let mut counter_ctx = at(3.0);
        for bit in [0x1000, 0x10000] {
            assert!(!activator_conditions_allow(bit, &counter_ctx));
        }
        counter_ctx.can_answer = true;
        counter_ctx.blow_caught = true;
        for bit in [0x1000, 0x10000] {
            assert!(activator_conditions_allow(bit, &counter_ctx));
        }
        let mut ground_ctx = at(3.0);
        assert!(!activator_conditions_allow(0x200000, &ground_ctx));
        ground_ctx.shot_met_ground = true;
        assert!(activator_conditions_allow(0x200000, &ground_ctx));
        let mut blk_ctx = at(3.0);
        blk_ctx.hit_guarded = true;
        assert!(!activator_conditions_allow(0x8, &blk_ctx));
        assert!(activator_conditions_allow(0x10, &blk_ctx));
        assert!(activator_conditions_allow(0x18, &blk_ctx));
        let mut broken_ctx = at(3.0);
        broken_ctx.stamina_broken = true;
        assert!(!activator_conditions_allow(0x2000000, &broken_ctx));
        assert!(activator_conditions_allow(0x2000000, &near));
    }

    #[test]
    fn share_states_play_from_the_character_bac() {
        // The game keeps the movement actions in `_PLAYER.bac` (ids from
        // 0), which is where a default `BacSet` looks for them.
        let mut f = Fighter::new(0, "test", Team::Alpha, Vec3::Y * FIGHTER_HALF_HEIGHT);
        f.set_bac(Arc::new(crate::mob_action::BacSet::with_chara(
            crate::scenario::demo_bac(),
        )));
        f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        ticks(&mut f, 2, 0, 0);
        assert!(f.state.id.is_idle());
        assert_eq!(f.cur_action(), cmn::IDLE_GROUND);
    }

    #[test]
    fn boost_tap_is_a_step_and_a_hold_is_a_dash() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 3, btn::BOOST, 127);
        assert_eq!(f.state.id, MobStateId::BoostDash);
        assert_eq!(f.cur_action(), cmn::BOOST_START);
        ticks(&mut f, 1, 0, 127);
        assert_eq!(f.cur_action(), cmn::STEP_FWD[1]);
        ticks(&mut f, 20, 0, 0);
        assert!(f.state.id.is_idle());

        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 20, btn::BOOST, 127);
        assert_eq!(f.cur_action(), cmn::BOOST_LOOP);
        assert!(f.has_boost_aura());
        ticks(&mut f, 1, btn::BOOST, 0);
        assert_eq!(f.cur_action(), cmn::BOOST_STOP);
        assert!(!f.has_boost_aura(), "it ends as the stop begins");
    }

    #[test]
    fn a_broken_fighter_neither_steps_nor_dashes() {
        let broken = || {
            let mut f = fighter();
            ticks(&mut f, 2, 0, 0);
            f.stats
                .start_stamina_break(-1.0, &mut f.stamina, f.max_stamina);
            f
        };
        // A tap, a hold, and boost held before the stick tilts, which goes
        // through the cancel windows.
        for (first, stick) in [(btn::BOOST, 127), (0, 127), (btn::BOOST, 0)] {
            let mut f = broken();
            ticks(&mut f, 3, first, stick);
            for _ in 0..20 {
                ticks(&mut f, 1, btn::BOOST, 127);
                assert_ne!(f.state.id, MobStateId::BoostDash);
            }
            ticks(&mut f, 1, 0, 127);
            assert_eq!(f.state.id, MobStateId::Run, "it can still run");
        }
        // It can again once the break is over.
        let mut f = broken();
        f.stats.stamina_break_frames = 1.0;
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 3, btn::BOOST, 127);
        assert_eq!(f.state.id, MobStateId::BoostDash);
    }

    #[test]
    fn a_boost_dash_takes_stamina_until_it_breaks() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 20, btn::BOOST, 127);
        assert_eq!(f.cur_action(), cmn::BOOST_LOOP);
        let before = f.stamina;
        ticks(&mut f, 10, btn::BOOST, 127);
        assert!((before - f.stamina - 10.0 * BOOST_STAMINA_PER_FRAME).abs() < 1e-3);
        f.stamina = BOOST_STAMINA_PER_FRAME;
        ticks(&mut f, 2, btn::BOOST, 127);
        assert!(f.stats.is_stamina_broken());
        assert_eq!(f.cur_action(), cmn::BOOST_STOP);

        // A break from elsewhere stops the dash too.
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 20, btn::BOOST, 127);
        f.stats
            .start_stamina_break(-1.0, &mut f.stamina, f.max_stamina);
        ticks(&mut f, 1, btn::BOOST, 127);
        assert_eq!(f.cur_action(), cmn::BOOST_STOP);
    }

    #[test]
    fn tapped_step_beside_a_target_is_a_side_step() {
        let mut f = fighter();
        let target = at(0.0, 20.0);
        tick(&mut f, 0, 0, target);
        // Dash toward world +X with the target ahead on +Z.
        let input = |buttons| PlayerInput {
            buttons,
            stick_x: 127,
            ..Default::default()
        };
        for b in [btn::BOOST, btn::BOOST, 0] {
            f.update_command(&input(b), target);
        }
        // Facing the target (+Z), the character's right is -X, so a dash to
        // +X is a step to its left (local -X).
        assert_eq!(f.cur_action(), cmn::STEP_SIDE2[1]);
        assert!(f.facing.z > 0.99, "facing {}", f.facing);
        let along = f.local_to_world(-Vec3::X);
        assert!(along.x > 0.99, "side step goes {along}");
    }

    #[test]
    fn step_cancel_out_of_back_step_reorients_toward_target_past_lock_range() {
        let mut f = fighter();
        // Beyond LOCK_MOVE_RANGE (5 m): previously `entry_action = STEP_BACK`
        // inherited side=1, forcing a second STEP_BACK facing away from target.
        let target = at(0.0, 10.0);
        tick(&mut f, 0, 0, target);
        // Step 1: back-step away from target (-Z, stick_y = -127 with camera_yaw = 0).
        let back_in = |buttons| PlayerInput {
            buttons,
            stick_y: -127,
            ..Default::default()
        };
        for b in [btn::BOOST, 0] {
            f.update_command(&back_in(b), target);
        }
        assert_eq!(f.cur_action(), cmn::STEP_BACK[1]);
        assert!(f.facing.z > 0.99, "back step faces target: {}", f.facing);

        // Cancel directly from STEP_BACK into a forward step toward target (+Z, stick_y = +127).
        let fwd_in = |buttons| PlayerInput {
            buttons,
            stick_y: 127,
            ..Default::default()
        };
        f.stick_world = fwd_in(btn::BOOST).world_stick();
        f.change_state(MobStateId::BoostDash);
        assert_eq!(f.state.entry_action, cmn::STEP_BACK[1]);
        f.update_command(&fwd_in(0), target);
        assert_eq!(
            f.cur_action(),
            cmn::STEP_FWD[1],
            "cancelling back-step toward target must play STEP_FWD"
        );
        assert!(
            f.facing.z > 0.99,
            "forward step after back-step must face target (+Z), got {}",
            f.facing
        );
    }

    #[test]
    fn jump_then_rise_then_fall_and_land() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 1, btn::JUMP | btn::ASCEND, 0);
        assert_eq!(f.state.id, MobStateId::Jump);
        ticks(&mut f, 30, btn::JUMP | btn::ASCEND, 0);
        assert_eq!(f.state.id, MobStateId::Rise);
        assert!(f.altitude() > 1.0, "altitude {}", f.altitude());
        ticks(&mut f, 2, 0, 0);
        assert!(f.state.id.is_idle());
        assert!(f.airborne);
        assert_eq!(f.cur_action(), cmn::IDLE_AIR);
        let hover = f.position.y;
        ticks(&mut f, 20, 0, 0);
        assert_eq!(f.position.y, hover, "idle in the air hovers");
        ticks(&mut f, 1, btn::DESCEND, 0);
        assert_eq!(f.state.id, MobStateId::Fall);
        ticks(&mut f, 200, btn::DESCEND, 0);
        assert!(!f.airborne);
        ticks(&mut f, 1, 0, 0);
        assert!(f.state.id.is_idle());
        assert_eq!(f.cur_action(), cmn::IDLE_GROUND);
    }

    #[test]
    fn a_tapped_jump_comes_back_down() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        let start = f.position;
        ticks(&mut f, 1, btn::JUMP | btn::ASCEND, 127);
        assert_eq!(f.cur_action(), cmn::JUMP + jump::FORWARD);
        let mut highest: f32 = 0.0;
        let mut frames = 0;
        while f.state.id == MobStateId::Jump && frames < 200 {
            ticks(&mut f, 1, 0, 0);
            highest = highest.max(f.altitude());
            frames += 1;
        }
        assert!((1.5..5.0).contains(&highest), "height {highest}");
        assert!(frames < 120, "{frames} frames");
        assert!(!f.in_air() && f.altitude() < 0.01);
        assert!(f.position.z - start.z > 3.0, "at {}", f.position);
        assert!(f.position.x.abs() < 0.01);
    }

    #[test]
    fn guard_starts_loops_and_ends() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 1, btn::GUARD, 0);
        assert_eq!(f.state.id, MobStateId::Guard);
        assert_eq!(f.cur_action(), cmn::GUARD_START[0]);
        ticks(&mut f, 40, btn::GUARD, 0);
        assert_eq!(f.cur_action(), cmn::GUARD_LOOP[0]);
        ticks(&mut f, 1, 0, 0);
        assert_eq!(f.cur_action(), cmn::GUARD_END[0]);
        ticks(&mut f, 30, 0, 0);
        assert!(f.state.id.is_idle());
    }

    #[test]
    fn relative_directions_match_the_exe() {
        let fwd = Vec3::new(0.0, 0.0, -1.0);
        assert_eq!(classify_relative_dir4(fwd, Vec3::new(0.2, 0.0, -1.0)), 0);
        assert_eq!(classify_relative_dir4(fwd, Vec3::new(0.0, 0.0, 1.0)), 1);
        // 100° away is still a side, past 105° is behind.
        let side = classify_relative_dir4(fwd, Vec3::new(1.0, 0.0, 0.17));
        assert_ne!(side, 1);
        assert_eq!(classify_relative_dir4(fwd, Vec3::new(1.0, 0.0, 0.3)), 1);
        assert_eq!(classify_relative_dir4(fwd, Vec3::new(1.0, 0.0, 0.0)), 2);
        assert_eq!(classify_relative_dir4(fwd, Vec3::new(-1.0, 0.0, 0.0)), 3);
    }

    /// The demo's actions plus a turn-around: 28 frames that take the body
    /// half a turn around.
    fn turning_fighter() -> Fighter {
        use toki_formats::bac::{BacEntry, BacTypeItems};
        use toki_formats::ean::{EanNode, KeyframeTrack};

        let mut set = demo_bac_set();
        let anims = set.cmn_anims.as_mut().unwrap();
        let mut clip = anims.clips[0x38].clone().unwrap();
        clip.frame_count = 28;
        clip.base_node = Some(Arc::new(EanNode {
            rotation: Some(KeyframeTrack {
                frames: vec![0, 27],
                values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.0]],
            }),
            ..Default::default()
        }));
        anims.clips.push(Some(clip));
        let index = anims.clips.len() as i16 - 1;
        let bac = set.slots[crate::mob_action::slot::CMN].as_mut().unwrap();
        let mut turn = bac.entries[0x38].clone();
        let BacTypeItems::Animation(items) = &mut turn.types[0] else {
            unreachable!()
        };
        items[0].ean_index = index;
        let turn_idx = TURN_AROUND as usize;
        while bac.entries.len() <= turn_idx {
            bac.entries.push(BacEntry {
                index: bac.entries.len(),
                flags: 0,
                unk06: 0,
                types: Vec::new(),
            });
        }
        turn.index = turn_idx;
        bac.entries[turn_idx] = turn;
        let mut f = fighter();
        f.set_bac(Arc::new(set));
        f.facing = Vec3::NEG_Z;
        f.state.id = MobStateId::ShootingFw;
        f.shooting.ready = true;
        f
    }

    #[test]
    fn turns_around_before_moving_with_the_back_to_the_target() {
        let mut f = turning_fighter();
        let target = at(0.0, 20.0);
        tick(&mut f, 0, 0, target);
        // Stick up is toward the target, behind the fighter.
        tick(&mut f, 0, 127, target);
        assert!(f.is_turning_around());
        assert_eq!(f.facing, Vec3::NEG_Z, "the clip turns the body");
        let mut frames = 1;
        let (mut yaw, mut folded) = (0.0, 0.0);
        while f.is_turning_around() {
            (yaw, folded) = (f.mob_action.root_yaw(), f.mob_action.root_yaw_folded());
            tick(&mut f, 0, 127, target);
            frames += 1;
        }
        // Tracking reads a clip that has turned right around as not turned.
        assert!(yaw.abs() > 2.9 && folded.abs() < 0.25, "{yaw} {folded}");
        assert_eq!(frames, 29);
        assert!(f.root_turn().abs() > 3.0);
        assert!(f.facing.z > 0.99, "facing {}", f.facing);
        ticks_at(&mut f, 3, 127, target);
        assert_eq!(f.state.id, MobStateId::Run);
        assert!(!f.is_turning_around());
    }

    #[test]
    fn stick_directions_follow_the_turn_of_the_clip() {
        use crate::command::dir;
        let sides = dir::CHARA_FWD | dir::CHARA_BACK;
        let mut f = turning_fighter();
        let target = at(0.0, 20.0);
        tick(&mut f, 0, 0, target);
        // Toward the target: behind the fighter until the clip has turned it.
        tick(&mut f, 0, 127, target);
        assert!(f.is_turning_around());
        assert_eq!(f.command.head_frame().dir & sides, dir::CHARA_BACK);
        ticks_at(&mut f, 24, 127, target);
        assert!(f.is_turning_around());
        assert_eq!(f.facing, Vec3::NEG_Z);
        assert_eq!(f.command.head_frame().dir & sides, dir::CHARA_FWD);
    }

    #[test]
    fn attacks_still_work_after_one_was_lost_in_a_turn() {
        let target = at(0.0, 20.0);
        let mut f = turning_fighter();
        f.set_bcm(demo_commands());
        tick(&mut f, 0, 0, target);
        tick(&mut f, 0, 127, target);
        assert!(f.is_turning_around());
        ticks_at(&mut f, 5, 0, target);
        tick(&mut f, btn::LIGHT, 0, target);
        assert!(f.command.current_entry().is_some_and(|e| e.bac_id > 0));
        assert_eq!(f.pending, Some(PendingState::Run));
        ticks_at(&mut f, 40, 0, target);
        assert!(f.state.id.is_idle());
        tick(&mut f, btn::LIGHT, 0, target);
        assert_eq!(f.state.id, MobStateId::Skill);
    }

    #[test]
    fn an_attack_out_of_a_turn_has_the_target_in_front_for_the_tick() {
        let target = at(0.0, 20.0);
        let mut f = turning_fighter();
        f.set_bcm(demo_commands());
        tick(&mut f, 0, 0, target);
        tick(&mut f, 0, 127, target);
        ticks_at(&mut f, 5, 0, target);
        assert!(f.target_behind);
        tick(&mut f, btn::LIGHT, 127, target);
        assert!(!f.is_turning_around());
        assert!(f.is_target_behind(), "the clip had only begun to turn");
        assert!(!f.target_behind);
        tick(&mut f, 0, 0, target);
        assert!(f.target_behind);
    }

    #[test]
    fn a_skill_begun_from_a_jump_turns_to_a_target_behind() {
        use crate::mob_action::{SLOT_BASE_IDS, slot};
        use toki_formats::bac::{BacItemHeader, BacTracking, BacTypeItems};
        const ACTION: usize = 10;
        let mut set = demo_bac_set();
        let mut bac = crate::scenario::demo_bac();
        bac.entries[ACTION]
            .types
            .push(BacTypeItems::Tracking(vec![BacTracking {
                hdr: BacItemHeader {
                    start_time: 0,
                    duration: 10,
                    unk04: 0,
                    cond_flags: 0,
                },
                rate: 1.0,
                mode: 0,
                flags: 0,
                pad0e: 0,
            }]));
        set.slots[slot::SKILL0] = Some(bac);
        let mut entry = crate::scenario::demo_bcm().entries[1];
        entry.bac_entry_id_1c = 0x60;
        let result = CommandResult {
            resolved: Some(entry),
            ..Default::default()
        };
        let faces = |from: MobStateId| {
            let mut f = fighter();
            f.set_bac(Arc::new(set.clone()));
            f.facing = Vec3::Z;
            f.state.id = from;
            f.enter_skill(SLOT_BASE_IDS[slot::SKILL0] + ACTION as i32, &result);
            for _ in 0..3 {
                tick(&mut f, 0, 0, at(0.0, -6.0));
            }
            assert_eq!(f.state.id, MobStateId::Skill);
            f.facing.z
        };
        assert!(faces(MobStateId::Jump) < -0.99);
        assert!(faces(MobStateId::Fall) > 0.99);
    }

    #[test]
    fn follow_ups_go_the_way_an_attack_has_turned() {
        use toki_formats::bac::{BacItemHeader, BacTracking, BacTypeItems};
        /// The turning clip, as an attack such as a backhit.
        const TURNING_ATTACK: i32 = TURN_AROUND - 1;

        let mut f = turning_fighter();
        let mut bac = Arc::clone(f.mob_action.bac());
        let set = Arc::make_mut(&mut bac);
        let cmn = set.slots[crate::mob_action::slot::CMN].as_mut().unwrap();
        cmn.entries[TURNING_ATTACK as usize].types =
            cmn.entries[TURN_AROUND as usize].types.clone();
        // Every attack of the character turns to a target ahead.
        let chara = set.slots[crate::mob_action::slot::CHARA].as_mut().unwrap();
        for entry in &mut chara.entries {
            entry.types.push(BacTypeItems::Tracking(vec![BacTracking {
                hdr: BacItemHeader {
                    start_time: 0,
                    duration: 10,
                    unk04: 0,
                    cond_flags: 0,
                },
                rate: 1.0,
                mode: 0,
                flags: 0,
                pad0e: 0,
            }]));
        }
        f.set_bac(bac);
        f.set_bcm(demo_commands());

        // Both out of reach and close enough to touch.
        for distance in [1.0, 6.0] {
            let mut f = f.clone();
            f.facing = Vec3::Z;
            let target = at(0.0, distance);
            tick(&mut f, 0, 0, target);
            f.state.id = MobStateId::Skill;
            f.play(TURNING_ATTACK);
            ticks_at(&mut f, 26, 0, target);
            tick(&mut f, btn::LIGHT, 0, target);
            assert_ne!(f.cur_action(), TURNING_ATTACK);
            ticks_at(&mut f, 5, 0, target);
            assert_eq!(f.state.id, MobStateId::Skill);
            assert!(f.facing.z < -0.9, "{distance} m: {}", f.facing);
        }
    }

    fn demo_commands() -> Arc<crate::BcmSet> {
        Arc::new(crate::BcmSet::with_base(crate::scenario::demo_bcm()))
    }

    fn ticks_at(f: &mut Fighter, n: usize, stick_y: i8, target: Option<LockTarget>) {
        for _ in 0..n {
            tick(f, 0, stick_y, target);
        }
    }

    #[test]
    fn no_turn_around_when_moving_on_or_switched_off() {
        // Away from the target is ahead for this fighter.
        let target = at(0.0, 20.0);
        let mut f = turning_fighter();
        tick(&mut f, 0, 0, target);
        tick(&mut f, 0, -127, target);
        assert_eq!(f.state.id, MobStateId::Run);
        assert!(!f.is_turning_around());

        let mut f = turning_fighter();
        f.homebrew.no_turn_around = true;
        tick(&mut f, 0, 0, target);
        tick(&mut f, 0, 127, target);
        assert_eq!(f.state.id, MobStateId::Run);
        assert!(!f.is_turning_around());
    }

    #[test]
    fn an_attack_while_running_away_waits_for_the_turn_around() {
        let target = at(0.0, 20.0);
        let mut f = turning_fighter();
        ticks_at(&mut f, 20, -127, target);
        assert_eq!(f.state.id, MobStateId::Run);
        f.begin_skill(30, &CommandResult::default());
        assert!(f.is_turning_around());
        ticks_at(&mut f, 40, 0, target);
        assert_eq!(f.state.id, MobStateId::Skill);
        assert_eq!(f.mob_action.action_id(), 30);
        assert!(f.facing.z > 0.99, "facing {}", f.facing);
    }

    #[test]
    fn an_attack_from_idle_turns_to_the_target_first() {
        let target = at(0.0, 20.0);
        let mut f = turning_fighter();
        ticks_at(&mut f, 10, 0, target);
        assert!(f.state.id.is_idle());
        f.begin_skill(30, &CommandResult::default());
        assert!(f.is_turning_around());
        ticks_at(&mut f, 28, 0, target);
        assert_eq!(f.mob_action.action_id(), 30);
        assert!(f.facing.z > 0.99, "facing {}", f.facing);

        // Without the animation, it faces the target at once.
        for stick_y in [0, -127] {
            let mut f = turning_fighter();
            f.homebrew.no_turn_around = true;
            ticks_at(&mut f, 20, stick_y, target);
            assert_eq!(f.facing, Vec3::NEG_Z);
            f.begin_skill(30, &CommandResult::default());
            assert_eq!(f.mob_action.action_id(), 30);
            assert!(f.facing.z > 0.99, "facing {}", f.facing);
        }
    }

    #[test]
    fn nothing_but_a_backhit_cuts_the_turn_around_short() {
        let target = at(0.0, 20.0);
        let turning = || {
            let mut f = turning_fighter();
            tick(&mut f, 0, 0, target);
            ticks_at(&mut f, 5, 127, target);
            assert!(f.is_turning_around());
            f
        };
        for button in [btn::GUARD, btn::BOOST, btn::ASCEND] {
            let mut f = turning();
            for _ in 0..15 {
                tick(&mut f, button, 0, target);
                assert!(f.is_turning_around(), "button {button:#x}");
            }
        }

        // An attack is lost while a run waits.
        let mut f = turning();
        tick(&mut f, 0, 0, target);
        f.begin_skill(30, &CommandResult::default());
        assert!(f.is_turning_around());
        assert_eq!(f.pending, Some(PendingState::Run));
        // A backhit (stick at the target behind) is not.
        tick(&mut f, btn::LIGHT, 127, target);
        f.begin_skill(30, &CommandResult::default());
        assert_eq!(f.mob_action.action_id(), 30);
        assert!(f.pending.is_none());
    }

    #[test]
    fn guarding_does_not_turn_to_the_target() {
        let mut f = fighter();
        f.facing = Vec3::X;
        for _ in 0..40 {
            tick(&mut f, btn::GUARD, 0, at(0.0, 4.0));
        }
        assert_eq!(f.state.id, MobStateId::Guard);
        assert_eq!(f.facing, Vec3::X);
    }

    #[test]
    fn flying_away_from_the_target_ends_strafing_unless_kept() {
        let strafing_after = |keep_strafing| {
            let mut f = fighter();
            f.homebrew.keep_strafing = keep_strafing;
            f.position.y += 5.0;
            f.airborne = true;
            f.facing = Vec3::Z;
            // Away from the target, past the range it is circled in.
            for _ in 0..90 {
                tick(&mut f, 0, -127, at(0.0, 4.0));
            }
            assert!(f.position.z < -2.0, "at {}", f.position);
            assert_eq!(f.state.id, MobStateId::Run);
            (f.strafing, f.facing.z > 0.99)
        };
        assert_eq!(strafing_after(false), (false, false));
        assert_eq!(strafing_after(true), (true, true));
    }

    #[test]
    fn homebrew_options_read_the_environment() {
        let with = |value: &'static str| {
            Homebrew::from_env(|name| (name == "TOKI_KEEP_STRAFING").then(|| value.to_owned()))
        };
        assert!(with("1").keep_strafing && !with("1").no_turn_around);
        assert_eq!(with("0"), Homebrew::default());
    }
}
