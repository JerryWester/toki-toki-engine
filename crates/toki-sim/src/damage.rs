//! Hit confirmation, damage resolution, knockback physics, guard / Just Guard,
//! super armor, invulnerability, hitstop, and reaction-flag helpers.
//!
//! Ported from `dbxv2_slop_decomp`:
//! - `Mob::vf70` (`mob_decomp.cpp:14579`): priority hit selection, damage,
//!   Just Guard, super armor, stamina drain, Ki gain, hitstop, combo counters.
//! - `Mob::vf75` (`mob_decomp.cpp:8395`): attacker hit/block flags (`0x10000` /
//!   `0x20000`), attacker hitstop, and attacker Ki gain.
//! - `Mob::vf76` (`mob_decomp.cpp:11381`): applying reaction state & hitstop.
//! - `Mob::Func0E1590` (`mob_decomp.cpp:16212`): mapping BDM `damage_type` ->
//!   [`MobStateId`].
//! - `Mob::Func0D9390` (`mob_decomp.cpp:10854`): Just Guard attacker slowdown,
//!   pushback, stamina drain, and guard break.
//! - `MobStateUtil::CalcThrow` (`MobStateUtil.cpp:329`): knockback velocity &
//!   gravity.
//! - `MobStateUtil::TurnGuardSides` (`MobStateUtil.cpp:651`,
//!   `AdjustDamageReactionFlags` `0x14011fb50`): rotating reaction direction
//!   flags relative to hit direction.

use glam::Vec3;
use toki_formats::bdm::{BdmSubEntry, damage_type, hit_flags, state_index};
use toki_formats::chara_stats::HitRates;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::hit::{HitResult, ShotHit, SpecialHit};
use crate::mob_state::{MobStateId, classify_relative_dir4};
use crate::mob_stats::calc_damage;
use crate::rng::EmRandom;
use crate::status::{AutoDodge, immune};
use crate::super_soul::SoulHit;
use crate::terrain::Terrain;
use crate::{BattleWorld, DEFAULT_SEED, FIXED_DT, math};

/// BAC Type `0x03` invulnerability / super-armor types (`Mob::vf77`).
pub mod invuln_type {
    /// Full invulnerability: ignores all hits.
    pub const FULL: i16 = 0;
    /// Super armor: takes the damage and gains ki, but no reaction.
    pub const SUPER_ARMOR: i16 = 2;
    /// Neither damage nor reaction nor ki.
    pub const UNBREAKABLE_ARMOR: i16 = 3;
    /// Counters: as above, but only against the kind of hit (blow or shot)
    /// that the next command answers, and without effects or sounds.
    pub const COUNTER: i16 = 6;
    /// The same without hitstop.
    pub const COUNTER_NO_STOP: i16 = 7;
    /// Loses stamina instead of health, until it breaks.
    pub const STAMINA_ARMOR: i16 = 5;
    /// Takes every hit without damage or reaction.
    pub const ABSORB: i16 = 8;
    /// Extended super armor variants (`Mob::vf70` / `Mob::Func0DF7B0`).
    pub const UNBREAKABLE_ARMOR_EXT: i16 = 0x13;
    pub const SUPER_ARMOR_EXT: i16 = 0x14;
    pub const STAMINA_ARMOR_EXT: i16 = 0x15;
    /// Ends shots ([`crate::status::Barrier`]), and does nothing else.
    pub const BARRIER: i16 = 0x17;
}

/// Just Guard timing window in 60 Hz frames (`m_guardTime2f4 <= 12.0`).
pub const JUST_GUARD_WINDOW_FRAMES: f32 = 12.0;

/// Default post-hit invincibility duration in frames (`SetInvincibleTime(10.0)`).
pub const DEFAULT_HIT_INVINCIBLE_FRAMES: f32 = 10.0;

/// Just Guard defender invincibility grace in frames (`MobShareStateJustGuard::OnEnter`).
pub const JUST_GUARD_INVINCIBLE_FRAMES: f32 = 20.0;

/// Just Guard Ki bonus granted to the defender (`MobAddKi(100.0)`).
pub const JUST_GUARD_KI_BONUS: f32 = 100.0;

/// Just Guard stamina penalty dealt to the attacker (`Mob::Func0D9390`).
pub const JUST_GUARD_ATTACKER_STAMINA_LOSS: f32 = 100.0;

/// Just Guard attacker slowdown multiplier & duration (`Mob::Func0D9390`).
pub const JUST_GUARD_ATTACKER_SLOW_RATE: f32 = 0.25;
pub const JUST_GUARD_ATTACKER_SLOW_FRAMES: f32 = 30.0;

/// Maximum downward fall speed per frame during airborne knockback (`mob_decomp.cpp:9560`).
pub const AIR_DAMAGE_MAX_FALL: f32 = -0.4;

/// Default airborne knockback gravity per frame^2 when `launch_accel_y == 0`.
pub const DEFAULT_LAUNCH_GRAVITY: f32 = -0.0125;

/// Outcome of resolving a hit on a fighter this tick (for logging, HUD, tests).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedHit {
    pub attacker: usize,
    pub victim: usize,
    pub hit_id: u32,
    /// The BDM entry that counted, after the tables for special cases.
    pub bdm_entry_id: i32,
    pub damage: f32,
    pub guarded: bool,
    pub just_guarded: bool,
    pub guard_broken: bool,
    pub super_armored: bool,
    /// A barrier ended the shot (hit code 0x21).
    pub reflected: bool,
    pub ko: bool,
    pub next_state: Option<MobStateId>,
    /// What landed, unless guarded.
    pub special: Option<SpecialHit>,
    /// Slot of the attacker's skill, guarded or not, or -1 if it is none or
    /// does not count for Super Souls.
    pub skill_slot: i32,
    pub source: HitSource,
}

/// Where a hit came from, for the results of a quest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitSource {
    /// Slot of the attacker's skill, or -1.
    pub slot: i32,
    pub is_shot: bool,
    pub from_behind: bool,
}

impl From<&HitResult> for HitSource {
    fn from(hit: &HitResult) -> Self {
        Self {
            slot: hit.skill_slot,
            is_shot: hit.shot.is_some(),
            from_behind: hit.bdm_state as usize == state_index::FROM_BEHIND,
        }
    }
}

impl Checksum for ResolvedHit {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            attacker,
            victim,
            hit_id,
            bdm_entry_id,
            damage,
            guarded,
            just_guarded,
            guard_broken,
            super_armored,
            reflected,
            ko,
            next_state,
            special,
            skill_slot,
            // Follows from the hit.
            source: _,
        } = self;
        attacker.checksum(h);
        victim.checksum(h);
        hit_id.checksum(h);
        bdm_entry_id.checksum(h);
        damage.checksum(h);
        guarded.checksum(h);
        just_guarded.checksum(h);
        guard_broken.checksum(h);
        super_armored.checksum(h);
        // Recordings made before this existed still match.
        if *reflected {
            reflected.checksum(h);
        }
        ko.checksum(h);
        next_state.checksum(h);
        special.map_or(0, |s| s as u32).checksum(h);
        skill_slot.checksum(h);
    }
}

/// Per-fighter combat reaction, hitstop, invulnerability, and knockback state.
#[derive(Debug, Clone, PartialEq)]
pub struct DamageState {
    /// Hitstop freeze frames remaining (`Mob::m_value1ea8`, 60 Hz frames).
    pub hitstop_frames: f32,
    /// `Mob +0x54 & 0x2000`: frozen in hitstop this tick (extends BCM buffer).
    pub in_hitstop: bool,
    /// Slow motion after a hit: how long it lasts and the share of the speed
    /// that is left (`Mob +0x1eac` and `+0x1eb0`). The next state ends it.
    pub slow_frames: f32,
    pub slow_rate: f32,
    /// Post-hit / Just Guard / wakeup invincibility frames remaining (`m_invincibleTime1e98`).
    pub invincible_frames: f32,
    /// Frames that the guard button has been held (`m_sub1fd0.m_guardTime2f4`).
    /// `(0.0..=12.0]` while playing guard start (`0x36`/`0x39`) enables Just Guard.
    pub guard_time: f32,
    /// `Mob +0x54 & 0x10000`: attacker's current action landed an unblocked hit.
    pub hit_landed: bool,
    /// `Mob +0x54 & 0x20000`: attacker's current action was guarded/blocked.
    pub hit_guarded: bool,
    /// `Mob +0x54 & 0x80000`: the current action's armour held off a hit.
    pub hit_held_off: bool,
    /// `Mob +0x54 & 0x20000000`: that hit was a blow. For shots see
    /// [`crate::shot::Shooting::caught`].
    pub blow_caught: bool,
    /// `Mob +0x54 & 0x100`: a blow of this action was just guarded, so it
    /// neither hits nor goes on into another attack. The next action ends it.
    pub cancel_locked: bool,
    /// `Mob +0x60 & 0x100000`: a shot of this action was just guarded, which
    /// closes the cancel windows with flag 0x40000. The next action ends it.
    pub shot_just_guarded: bool,

    // Push physics (`Mob +0x54 & 0x4000`, standing hitstun / guard / JG push)
    pub push_active: bool,
    pub push_vel: Vec3,
    pub push_decay: f32,

    // Launch / airborne knockback physics (`Mob +0x54 & 0x1000`)
    pub launch_active: bool,
    pub launch_accel: Vec3,

    // Pull physics (`Mob +0x5c & 0x200000`, `Mob::ApplyPull`)
    pub pull_active: bool,
    pub pull_target: Vec3,
    pub pull_speed: f32,
    pub pull_decay: f32,
    pub pull_in_air: bool,

    // Timers (`Mob::Timer1e38(0..5)`)
    /// `Timer1e38(0)` (`+0x1e38`): knockback gravity-delay timer, frames (`BDM +0x4E`).
    pub knockback_delay: f32,
    /// `Timer1e38(1)` (`+0x1e3c`): ukemi / `DownRecovery` lock timer, frames (`BDM +0x34`).
    pub recovery_lock: f32,
    /// `Timer1e38(2)` (`+0x1e40`): ground `Down` lock timer, frames (`BDM +0x36`).
    pub down_lock: f32,
    /// `Timer1e38(3)` (`+0x1e44`): ground bounce lock timer, frames (`BDM +0x38`).
    pub ground_bounce_lock: f32,
    /// `Timer1e38(4)` (`+0x1e48`): Z-vanish lockout timer, frames (`BDM +0x72`).
    pub vanish_lock: f32,

    // Snapshot of the winning hit (`Mob +0x1d70` / `+0x1d94`)
    pub hit_dir: Vec3,
    pub last_bdm_type: u16,
    pub last_bdm_flags: u32,
    pub last_bdm_launch: Vec3,
    pub last_bdm_gravity: f32,
    pub last_bdm_status_time: f32,
    /// `Mob +0x1df4` (`BDM +0x60`).
    pub last_bdm_mash: f32,
    /// `Mob::m_hitSteer1dce * 0.01` (`BDM +0x3A`).
    pub last_bdm_steer_weight: f32,
    /// `Mob::m_hitTime1de2` (`BDM +0x4E`): frames of the flight that must be free of walls.
    pub last_bdm_flight_frames: f32,

    /// Hits with this code do nothing for some frames (`m_code1e9c`, `m_time1ea0`; BAC function
    /// 0x63).
    pub ignored_code: i32,
    pub ignored_code_frames: f32,

    /// Ground/knockdown posture (`Mob +0x8c`): `1` = on back, `2` = face down.
    pub posture: u8,
    /// Wall normal encountered during `BlowDown` (triggers `WallDown`).
    pub hit_wall_normal: Option<Vec3>,
    /// Ceiling contact detected during `BlowDown` / `FloatDown`.
    pub ceiling_hit: bool,

    // Per-state scratch fields (plain data for deterministic rollback)
    /// `JustGuard::m_freezeTimer28` / `JustGuardDamage::m_hitstopTimer2c` (16.16 fixed frames).
    pub just_guard_freeze: i32,
    /// `JustGuardDamage::m_phase28`: 0 = hitstop, 1 = waiting for anim finish.
    pub just_guard_phase: u8,
    /// `JustGuardDamage::m_savedAnimSpeed30`.
    pub just_guard_saved_speed: f32,

    /// Saved launch accel / delay accel for `BlowDown`, `FloatDown`, `DamageAir`.
    pub air_saved_accel: Vec3,
    pub air_delay_accel: Vec3,
    pub air_facing_applied: bool,
    pub air_vel_applied: bool,
    pub air_vel_timer_mode: u8,
    pub air_ceiling_clamped: bool,
    pub air_ceiling_vel: Vec3,
    pub air_ceiling_disp: Vec3,
    pub float_delayed: bool,
    pub float_back_hit: bool,
    /// `MobShareStateStun::m_stunDurationFixed28` in 60 Hz frames.
    pub stun_duration_frames: f32,
    /// `Mob +0x2720`: the last hit was a blow, neither of a skill nor a shot.
    pub last_was_blow: bool,
    /// Per-fighter RNG (`Mob +0x90`) used by damage BAC selection.
    pub rng: EmRandom,
}

impl DamageState {
    pub fn new(fighter_id: u32) -> Self {
        Self {
            hitstop_frames: 0.0,
            in_hitstop: false,
            slow_frames: 0.0,
            slow_rate: 0.0,
            invincible_frames: 0.0,
            guard_time: 0.0,
            hit_landed: false,
            hit_guarded: false,
            hit_held_off: false,
            blow_caught: false,
            cancel_locked: false,
            shot_just_guarded: false,
            push_active: false,
            push_vel: Vec3::ZERO,
            push_decay: 1.0,
            launch_active: false,
            launch_accel: Vec3::ZERO,
            pull_active: false,
            pull_target: Vec3::ZERO,
            pull_speed: 0.0,
            pull_decay: 1.0,
            pull_in_air: false,
            knockback_delay: 0.0,
            recovery_lock: 0.0,
            down_lock: 0.0,
            ground_bounce_lock: 0.0,
            vanish_lock: 0.0,
            hit_dir: Vec3::Z,
            last_bdm_type: 0,
            last_bdm_flags: 0,
            last_bdm_launch: Vec3::ZERO,
            last_bdm_gravity: 0.0,
            last_bdm_status_time: 0.0,
            last_bdm_mash: 0.0,
            last_bdm_steer_weight: 0.0,
            last_bdm_flight_frames: 0.0,
            ignored_code: -1,
            ignored_code_frames: 0.0,
            posture: 1,
            hit_wall_normal: None,
            ceiling_hit: false,
            just_guard_freeze: 0,
            just_guard_phase: 0,
            just_guard_saved_speed: 1.0,
            air_saved_accel: Vec3::ZERO,
            air_delay_accel: Vec3::ZERO,
            air_facing_applied: false,
            air_vel_applied: false,
            air_vel_timer_mode: 1,
            air_ceiling_clamped: false,
            air_ceiling_vel: Vec3::ZERO,
            air_ceiling_disp: Vec3::ZERO,
            float_delayed: false,
            float_back_hit: false,
            stun_duration_frames: 90.0,
            last_was_blow: false,
            rng: EmRandom::new(DEFAULT_SEED ^ fighter_id.wrapping_mul(0x9e37_79b9)),
        }
    }

    /// `Mob::ResetDamageState` (`0x1400d51f0`): clears knockback physics and
    /// timers when returning to a non-damage state.
    pub fn reset_reaction_physics(&mut self) {
        self.push_active = false;
        self.push_vel = Vec3::ZERO;
        self.push_decay = 1.0;
        self.launch_active = false;
        self.launch_accel = Vec3::ZERO;
        self.pull_active = false;
        self.knockback_delay = 0.0;
        self.recovery_lock = 0.0;
        self.down_lock = 0.0;
        self.ground_bounce_lock = 0.0;
        self.vanish_lock = 0.0;
        self.hit_wall_normal = None;
        self.ceiling_hit = false;
        self.air_ceiling_clamped = false;
        self.air_ceiling_vel = Vec3::ZERO;
        self.air_ceiling_disp = Vec3::ZERO;
    }

    /// `Mob::SetVelocity` (`0x1400cea50`): starts a decaying push slide.
    pub fn set_push(&mut self, vel: Vec3, decay: f32) {
        self.push_vel = vel;
        self.push_decay = decay;
        self.push_active = true;
    }

    /// Whether hits of this kind do nothing for now (`Mob +0x1e9c`). Any other
    /// kind ends that.
    pub(crate) fn ignores(&mut self, code: u16) -> bool {
        if self.ignored_code_frames <= 0.0 {
            return false;
        }
        if self.ignored_code == i32::from(code) {
            return true;
        }
        self.ignored_code = -1;
        self.ignored_code_frames = 0.0;
        false
    }

    /// Raises `hitstop_frames` if `frames` is greater (`MobRaise`).
    pub fn raise_hitstop(&mut self, frames: f32) {
        if frames > self.hitstop_frames {
            self.hitstop_frames = frames;
        }
    }

    /// Slows the fighter down after a hit (`Mob::vf75`, `Mob::vf76`); the
    /// longer time and the higher speed win over what is left of another hit.
    pub fn raise_slow(&mut self, frames: f32, rate: f32) {
        self.slow_frames = self.slow_frames.max(frames);
        self.slow_rate = self.slow_rate.max(rate);
    }

    /// `Mob::ChangeState`: a new state starts at full speed.
    pub fn clear_slow(&mut self) {
        self.slow_frames = 0.0;
        self.slow_rate = 0.0;
    }

    /// The share of its speed that the fighter moves at.
    pub fn speed(&self) -> f32 {
        if self.slow_frames > 0.0 && self.slow_rate > 0.0 {
            self.slow_rate
        } else {
            1.0
        }
    }

    /// Hits pass for `frames` from now on, whatever was left before.
    pub fn set_invincible(&mut self, frames: f32) {
        self.invincible_frames = frames;
    }
}

impl Checksum for DamageState {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            hitstop_frames,
            in_hitstop,
            slow_frames,
            slow_rate,
            invincible_frames,
            guard_time,
            hit_landed,
            hit_guarded,
            hit_held_off,
            blow_caught,
            cancel_locked,
            shot_just_guarded,
            push_active,
            push_vel,
            push_decay,
            launch_active,
            launch_accel,
            pull_active,
            pull_target,
            pull_speed,
            pull_decay,
            pull_in_air,
            knockback_delay,
            recovery_lock,
            down_lock,
            ground_bounce_lock,
            vanish_lock,
            hit_dir,
            last_bdm_type,
            last_bdm_flags,
            last_bdm_launch,
            last_bdm_gravity,
            last_bdm_status_time,
            last_bdm_mash,
            last_bdm_steer_weight,
            last_bdm_flight_frames,
            ignored_code,
            ignored_code_frames,
            posture,
            hit_wall_normal,
            ceiling_hit,
            just_guard_freeze,
            just_guard_phase,
            just_guard_saved_speed,
            air_saved_accel,
            air_delay_accel,
            air_facing_applied,
            air_vel_applied,
            air_vel_timer_mode,
            air_ceiling_clamped,
            air_ceiling_vel,
            air_ceiling_disp,
            float_delayed,
            float_back_hit,
            stun_duration_frames,
            // Follows from the hits, which are part of the checksum.
            // Recordings made before it existed still match.
            last_was_blow: _,
            rng,
        } = self;
        hitstop_frames.checksum(h);
        in_hitstop.checksum(h);
        slow_frames.checksum(h);
        slow_rate.checksum(h);
        invincible_frames.checksum(h);
        guard_time.checksum(h);
        hit_landed.checksum(h);
        hit_guarded.checksum(h);
        hit_held_off.checksum(h);
        blow_caught.checksum(h);
        cancel_locked.checksum(h);
        shot_just_guarded.checksum(h);
        push_active.checksum(h);
        push_vel.checksum(h);
        push_decay.checksum(h);
        launch_active.checksum(h);
        launch_accel.checksum(h);
        pull_active.checksum(h);
        pull_target.checksum(h);
        pull_speed.checksum(h);
        pull_decay.checksum(h);
        pull_in_air.checksum(h);
        knockback_delay.checksum(h);
        recovery_lock.checksum(h);
        down_lock.checksum(h);
        ground_bounce_lock.checksum(h);
        vanish_lock.checksum(h);
        hit_dir.checksum(h);
        last_bdm_type.checksum(h);
        last_bdm_flags.checksum(h);
        last_bdm_launch.checksum(h);
        last_bdm_gravity.checksum(h);
        last_bdm_status_time.checksum(h);
        // Recordings made before status effects existed still match.
        if *last_bdm_mash != 0.0 {
            last_bdm_mash.checksum(h);
        }
        last_bdm_steer_weight.checksum(h);
        last_bdm_flight_frames.checksum(h);
        ignored_code.checksum(h);
        ignored_code_frames.checksum(h);
        posture.checksum(h);
        hit_wall_normal.checksum(h);
        ceiling_hit.checksum(h);
        just_guard_freeze.checksum(h);
        just_guard_phase.checksum(h);
        just_guard_saved_speed.checksum(h);
        air_saved_accel.checksum(h);
        air_delay_accel.checksum(h);
        air_facing_applied.checksum(h);
        air_vel_applied.checksum(h);
        air_vel_timer_mode.checksum(h);
        air_ceiling_clamped.checksum(h);
        air_ceiling_vel.checksum(h);
        air_ceiling_disp.checksum(h);
        float_delayed.checksum(h);
        float_back_hit.checksum(h);
        stun_duration_frames.checksum(h);
        rng.checksum(h);
    }
}

/// `MobStateUtil::TurnGuardSides` (`0x14011fb50`, also called
/// `AdjustDamageReactionFlags` in `MobShareState*.cpp`).
///
/// A hit names the sides that it pushes a victim who faces the attacker to:
/// `0x80` front, `0x100` right, `0x200` left. This turns them by where
/// `hit_dir` came from relative to `facing`. A side that ends up at the back has
/// no bit; the answer is whether there is one, and the victim then staggers as
/// if hit from behind. The parts of the body (`0x07`) and the strengths
/// (`0x38`) only get their defaults.
pub fn adjust_damage_reaction_flags(flags: &mut u32, facing: Vec3, hit_dir: Vec3) -> bool {
    const PARTS: u32 = 0x07;
    const STRENGTHS: u32 = 0x38;
    const FRONT: u32 = 0x80;
    const RIGHT: u32 = 0x100;
    const LEFT: u32 = 0x200;
    const SIDES: u32 = FRONT | RIGHT | LEFT;
    /// By [`classify_relative_dir4`]; nothing for the back.
    const BITS: [u32; 4] = [FRONT, 0, RIGHT, LEFT];

    for (group, default) in [(SIDES, FRONT), (STRENGTHS, STRENGTHS), (PARTS, PARTS)] {
        if *flags & group == 0 {
            *flags |= default;
        }
    }
    let from = Vec3::new(-hit_dir.x, 0.0, -hit_dir.z);
    let side = usize::from(classify_relative_dir4(facing, from));
    // Where each named side ends up when the hit comes from the front, the
    // back, the right or the left.
    let turned = [
        (FRONT, [0, 1, 2, 3][side]),
        (RIGHT, [2, 3, 1, 0][side]),
        (LEFT, [3, 2, 0, 1][side]),
    ];
    let named = *flags;
    *flags &= !SIDES;
    let mut from_behind = false;
    for (bit, to) in turned {
        if named & bit != 0 {
            *flags |= BITS[to];
            from_behind |= to == 1;
        }
    }
    from_behind
}

/// `Mob::Func0E1590` (`0x1400e1590`): maps a BDM `damage_type` to the target
/// [`MobStateId`], or `None` when the hit causes no state transition.
pub fn damage_type_to_state(code: u16, victim: &Fighter) -> Option<MobStateId> {
    let ko_state = || {
        if victim.in_air() {
            MobStateId::BlowDown
        } else {
            MobStateId::KuzureDown
        }
    };
    let immunity = match code {
        damage_type::BLIND => immune::BLIND,
        damage_type::SHOCK => immune::SHOCK,
        damage_type::SLEEP => immune::SLEEP,
        damage_type::PARALYSIS => immune::PARALYSIS,
        damage_type::STOP => immune::STOP,
        _ => 0,
    };
    if victim.statuses.is_immune(immunity) {
        return victim.stats.ko.then(ko_state);
    }
    match code {
        damage_type::NONE | damage_type::NO_REACTION_1D | 0x20..=0x22 => {
            victim.stats.ko.then(ko_state)
        }
        damage_type::GUARD => Some(if victim.stats.ko {
            ko_state()
        } else {
            MobStateId::DamageGuard
        }),
        damage_type::GUARD_BREAK => Some(MobStateId::GuardBreak),
        damage_type::NORMAL => Some(if victim.stats.ko {
            ko_state()
        } else if victim.state.id.is_air_damage_state() {
            MobStateId::DamageAir
        } else {
            MobStateId::Damage
        }),
        damage_type::YOROKE => Some(if victim.stats.ko {
            ko_state()
        } else {
            MobStateId::YorokeDamage
        }),
        damage_type::FLOAT_LOW
        | damage_type::FLOAT_HIGH
        | damage_type::FLOAT_BACK
        | damage_type::FLOAT_STAMINA_BREAK => Some(MobStateId::FloatDown),
        damage_type::BLOW_DOWN
        | damage_type::HEAVY_STAMINA_BREAK
        | damage_type::BLOW_A
        | damage_type::BLOW_B
        | damage_type::BLOW_C
        | damage_type::BLOW_D => Some(MobStateId::BlowDown),
        damage_type::SPIN_DOWN => Some(MobStateId::SpinDown),
        damage_type::LARGE_SHOT => Some(MobStateId::LargeShotDamage),
        damage_type::KUZURE_DOWN => Some(if victim.stats.ko {
            ko_state()
        } else {
            MobStateId::KuzureDown
        }),
        damage_type::BLIND => Some(MobStateId::Taiyou),
        damage_type::SQUASH => Some(MobStateId::SquashDown),
        damage_type::SHOCK => Some(MobStateId::ShockDamage),
        damage_type::SLEEP => Some(MobStateId::SleepDamage),
        damage_type::PARALYSIS => Some(MobStateId::ParalysisDamage),
        damage_type::STOP => Some(MobStateId::StopDamage),
        damage_type::TIME_STOP => Some(MobStateId::TimeStopDamage),
        damage_type::REACTION => Some(MobStateId::CmnReaction),
        // No hit has 0x13. The states of 0x16, 0x17 and 0x1e, which only missions use, are not
        // there.
        _ => victim.stats.ko.then(ko_state),
    }
}

/// How far off the throw the attacker may look to bend it: the cosine of 100 degrees.
const THROW_STEER_COS: f32 = -0.173_648_18;

/// Candidate yaw offsets (degrees) swept by `MobStateUtil::CalcThrow`
/// (`MobStateUtil.cpp:323`) to steer knockbacks away from walls.
const THROW_ANGLES_DEG: [f32; 11] = [
    0.0, -30.0, 30.0, -60.0, 60.0, -90.0, 90.0, -120.0, 120.0, -135.0, 135.0,
];

/// The velocity that a hit throws `f` with, while it is being thrown. Its own hits throw
/// their victims the same way.
pub(crate) fn thrown_velocity(f: &Fighter) -> Option<Vec3> {
    (f.state.id.is_air_damage_state() && f.damage.last_bdm_flags & hit_flags::THROWN_HITS != 0)
        .then_some(f.move_velocity)
}

/// `MobStateUtil::CalcThrow` (`MobStateUtil.cpp:329`): computes world-space
/// launch velocity (per frame) and gravity acceleration (per frame^2) from
/// the victim's saved BDM hit snapshot, steering away from stage walls when
/// `terrain` is provided.
pub fn calc_throw_velocity(
    victim: &Fighter,
    attacker_facing: Option<Vec3>,
    attacker_thrown: Option<Vec3>,
    terrain: Option<&Terrain>,
) -> (Vec3, Vec3) {
    let speed = victim.damage.last_bdm_launch;
    let flags = victim.damage.last_bdm_flags;

    let mut dir =
        Vec3::new(victim.damage.hit_dir.x, 0.0, victim.damage.hit_dir.z).normalize_or_zero();
    if dir == Vec3::ZERO {
        dir = Vec3::new(-victim.facing.x, 0.0, -victim.facing.z).normalize_or(Vec3::Z);
    }

    // Bent towards where the attacker looks, or where it is thrown itself.
    let steer = match attacker_thrown {
        Some(velocity) => Some((
            Vec3::new(velocity.x, 0.0, velocity.z).normalize_or_zero(),
            0.9,
        )),
        None if flags & hit_flags::THROW_STEERED != 0 => {
            attacker_facing.map(|aim| (aim, victim.damage.last_bdm_steer_weight))
        }
        None => None,
    };
    if let Some((aim, weight)) = steer
        && dir.dot(aim) >= THROW_STEER_COS
    {
        // The rotation to the direction halfway there applied twice, which is all the way, eased
        // from none by the weight without making it a unit quaternion again.
        let half = (dir + aim).normalize_or_zero();
        let turn = dir.cross(half) * weight;
        let w = 1.0 + (half.dot(dir) - 1.0) * weight;
        dir += 2.0 * turn.cross(turn.cross(dir) + dir * w);
    }

    let side = Vec3::Y.cross(dir);
    let mut velocity = dir * speed.z + side * speed.x;
    velocity.y += speed.y;
    if speed.y > 0.0 && velocity.y <= 0.0 {
        velocity.y = speed.y;
    }

    // Wall-avoidance sweep (`MobStateUtil.cpp:415..452`): take the first
    // unblocked angle (or the angle with the longest free flight).
    let pull_time = victim.damage.last_bdm_flight_frames;
    if let Some(terrain) = terrain
        && flags & hit_flags::THROW_IGNORE_WALLS == 0
        && pull_time > 0.0
        && velocity.normalize_or_zero().y.abs() <= 0.5
    {
        let from = victim.feet() + Vec3::Y * 0.25;
        // Throws look further ahead where they could leave the ring.
        let ahead = pull_time * if terrain.has_ring_out() { 1.3 } else { 1.0 };
        let mut best_dist_sq = -1.0f32;
        let mut best_vel = velocity;
        for &deg in &THROW_ANGLES_DEG {
            let rad = deg * (std::f32::consts::PI / 180.0);
            let s = math::sin(rad);
            let c = math::cos(rad);
            let mut turned = Vec3::new(
                c * velocity.x + s * velocity.z,
                velocity.y,
                -s * velocity.x + c * velocity.z,
            );
            let to = from + turned * ahead;
            let (dist_sq, blocked) = if let Some(hit) = terrain.cast_sphere(from, to, 0.05) {
                if hit.normal.y <= -0.9 && velocity.normalize_or_zero().y.abs() < 0.5 {
                    velocity.y = -velocity.y.abs();
                    turned.y = velocity.y;
                }
                (hit.center.distance_squared(from), true)
            } else {
                (to.distance_squared(from), false)
            };
            if dist_sq > best_dist_sq {
                best_dist_sq = dist_sq;
                best_vel = turned;
            }
            if !blocked {
                break;
            }
        }
        velocity = best_vel;
    }

    let grav_y = if victim.damage.last_bdm_gravity != 0.0 {
        victim.damage.last_bdm_gravity
    } else {
        let bac_grav = victim.mob_action.bac().params().gravity;
        if bac_grav != 0.0 {
            bac_grav
        } else {
            DEFAULT_LAUNCH_GRAVITY
        }
    };
    let accel = Vec3::new(0.0, grav_y, 0.0);
    (velocity, accel)
}

/// One hit while `Mob::vf70` works out what it does.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TakenHit {
    pub(crate) code: u16,
    damage: f32,
    recover_rate: f32,
    /// The armour of the victim's action took it.
    pub(crate) armored: bool,
    /// The recoverable health so far is lost.
    clears_recoverable: bool,
    /// Neither side freezes for it ([`crate::status::Barrier::without_stop`]).
    without_stop: bool,
}

/// `Mob::Func0DF7B0` (`0x1400df7b0`): what the armour of the victim's action (BAC type `0x03`)
/// makes of a hit. Counters of shots (0x16 and 0x18) and the kinds of giants are left out.
/// A barrier answers in [`Fighter::meet_barrier`].
fn apply_armor(victim: &Fighter, flags: u32, is_shot: bool, hit: &mut TakenHit) {
    use invuln_type::*;
    if matches!(hit.code, 0x16 | 0x17 | 0x18 | 0x1C | 0x1E) {
        return;
    }
    let Some(kind) = victim.armor() else {
        return;
    };
    if kind == ABSORB {
        hit.damage = 0.0;
        hit.recover_rate = 0.0;
        hit.code = damage_type::NONE;
        hit.armored = true;
        hit.clears_recoverable = true;
        return;
    }
    if matches!(kind, COUNTER | COUNTER_NO_STOP)
        && let Some(next) = victim.command.next_entry()
    {
        const ANSWERS_BLOWS: u32 = 0x10000;
        const ANSWERS_SHOTS: u32 = 0x20000;
        let other_kind = if is_shot {
            ANSWERS_BLOWS
        } else {
            ANSWERS_SHOTS
        };
        if next.cancel_flags & other_kind != 0 {
            return;
        }
    }
    if flags & hit_flags::BREAKS_ARMOR != 0
        && matches!(
            kind,
            SUPER_ARMOR | STAMINA_ARMOR | STAMINA_ARMOR_EXT | SUPER_ARMOR_EXT
        )
    {
        return;
    }
    if !matches!(kind, 1..=7 | 0x0F..=0x15 | 0x19) {
        return;
    }
    if matches!(kind, 3..=7 | UNBREAKABLE_ARMOR_EXT | STAMINA_ARMOR_EXT) {
        hit.damage = 0.0;
        hit.recover_rate = 1.0;
    }
    let broken = victim.stats.is_stamina_broken();
    let breaks_guard = hit.code == damage_type::GUARD_BREAK && victim.state.id == MobStateId::Guard;
    let reacts = match kind {
        0x10 | 0x19 => hit.code != damage_type::GRAB,
        SUPER_ARMOR | SUPER_ARMOR_EXT => hit.code == damage_type::GRAB || breaks_guard,
        0x0F => breaks_guard,
        STAMINA_ARMOR | STAMINA_ARMOR_EXT => broken || hit.code == damage_type::GUARD_BREAK,
        0x11 => broken,
        0x12 => broken && hit.code != damage_type::GRAB,
        _ => false,
    };
    if !reacts {
        hit.code = damage_type::NONE;
        hit.armored = true;
        hit.clears_recoverable = false;
    }
}

/// The victim's share of the ki of a hit (`Mob::vf70`).
fn victim_ki_share(kind: Option<i16>, state: Option<MobStateId>) -> f32 {
    match kind {
        Some(3..=7 | 0x13 | 0x15..=0x18) => 0.0,
        Some(1 | 2 | 0x14) => 0.25,
        _ if state == Some(MobStateId::DamageGuard) => 0.125,
        _ => 0.25,
    }
}

/// Whether a hit takes stamina (`Mob::vf70`): while guarding, and through some armour.
pub(crate) fn takes_stamina(victim: &Fighter, armored: bool, state: Option<MobStateId>) -> bool {
    let in_guard = matches!(victim.state.id, MobStateId::Guard);
    let guards = state == Some(MobStateId::DamageGuard);
    match victim.armor() {
        Some(5 | 0x15 | 0x11 | 0x12) if armored => true,
        Some(2 | 0x14) if armored => in_guard || guards,
        _ => guards,
    }
}

impl Fighter {
    /// What the barrier of the fighter makes of a shot (case 0x17 of
    /// `Mob::Func0DF7B0`, and the part of `Mob::vf70` about `m_flags60 & 4`).
    /// One that it does not stop breaks it.
    fn meet_barrier(&mut self, shot: &ShotHit, skill_slot: i32, flags: u32, hit: &mut TakenHit) {
        let Some(barrier) = self.statuses.barrier else {
            return;
        };
        if !barrier.stops(shot.power, skill_slot) {
            self.break_barrier();
            return;
        }
        // Other armour has had its say already.
        if self.armor() == Some(invuln_type::BARRIER) && flags & hit_flags::HITS_ARMOR == 0 {
            hit.damage = 0.0;
            hit.recover_rate = 0.0;
            hit.code = damage_type::NONE;
            hit.armored = true;
            hit.clears_recoverable = false;
        }
        if hit.code == damage_type::NONE {
            hit.code = damage_type::REFLECT;
            hit.without_stop = barrier.without_stop;
        }
    }

    /// `Mob::IsInvincible` (`0x1400e2d50`): ignores incoming hits while
    /// post-hit/wakeup/Just-Guard i-frames or BAC Type `0x03 == 0` are active,
    /// or while already in `Dead`, and while it recovers from being revived. Nothing hits a fighter in a clash either
    /// (`Mob::IgnoresHit`, `0x1400e2e10`).
    pub fn is_invincible(&self) -> bool {
        use MobStateId::{Dead, Dokabaki, Recovery};
        self.is_away()
            || matches!(self.state.id, Dead | Dokabaki | Recovery)
            || self.state.id.is_dual_attack() && !self.dual.is_open
            || self.damage.invincible_frames > 0.0
            || self.statuses.is_candy()
            || self.armor() == Some(invuln_type::FULL)
    }

    /// Whether the action is a counter that waits for a hit.
    pub fn is_countering(&self) -> bool {
        matches!(
            self.armor(),
            Some(invuln_type::COUNTER | invuln_type::COUNTER_NO_STOP)
        )
    }

    /// Whether a blow of this kind with these flags of its BDM entry gets past the armour.
    pub(crate) fn reacts_to(&self, code: u16, flags: u32) -> bool {
        let mut hit = TakenHit {
            code,
            damage: 0.0,
            recover_rate: 0.0,
            armored: false,
            clears_recoverable: true,
            without_stop: false,
        };
        apply_armor(self, flags, false, &mut hit);
        !hit.armored
    }

    /// `Mob::Func0EB1C0`: ticks down hitstop and sets `damage.in_hitstop`.
    /// Returns `true` when this tick is frozen by hitstop.
    ///
    /// The game does not count the tick in which an action begins, so a hit
    /// that starts a new one freezes its victim for a tick longer than it
    /// says. That spaces out the hits of a beam.
    pub(crate) fn tick_hitstop(&mut self) -> bool {
        if self.damage.hitstop_frames <= 0.0 {
            self.damage.in_hitstop = false;
            return false;
        }
        let begins = !self.damage.in_hitstop && self.mob_action.is_new();
        if !begins {
            self.damage.hitstop_frames = (self.damage.hitstop_frames - 1.0).max(0.0);
        }
        self.damage.in_hitstop = true;
        true
    }

    /// Ticks per-frame invincibility, damage timers (`Timer1e38(0..4)`) and the
    /// guard button's timer (`m_guardTime2f4`). `Mob::vf37` leaves them all alone
    /// during hitstop: a launched victim hangs for as long as its hit says
    /// after the freeze, not during it.
    pub(crate) fn tick_combat_timers(&mut self) {
        // The slow motion of a hit does not count the start of an action.
        if self.damage.slow_frames > 0.0 && self.mob_action.raw_frame() != -1 {
            self.damage.slow_frames = (self.damage.slow_frames - 1.0).max(0.0);
        }
        if self.damage.invincible_frames > 0.0 {
            self.damage.invincible_frames = (self.damage.invincible_frames - 1.0).max(0.0);
        }
        if self.damage.ignored_code_frames > 0.0 {
            self.damage.ignored_code_frames = (self.damage.ignored_code_frames - 1.0).max(0.0);
        }
        if self.damage.knockback_delay > 0.0 {
            self.damage.knockback_delay = (self.damage.knockback_delay - 1.0).max(0.0);
        }
        if self.damage.recovery_lock > 0.0 {
            self.damage.recovery_lock = (self.damage.recovery_lock - 1.0).max(0.0);
        }
        if self.state.id == MobStateId::Down {
            if self.damage.down_lock > 0.0 {
                self.damage.down_lock = (self.damage.down_lock - 1.0).max(0.0);
            }
        } else if !self.in_air() && self.state.id != MobStateId::Bound {
            self.damage.down_lock = 0.0;
        }
        if self.damage.ground_bounce_lock > 0.0 {
            self.damage.ground_bounce_lock = (self.damage.ground_bounce_lock - 1.0).max(0.0);
        }
        if self.damage.vanish_lock > 0.0 {
            self.damage.vanish_lock = (self.damage.vanish_lock - 1.0).max(0.0);
        }
        if let Some(frames) = &mut self.grab.evasive_lock {
            *frames = (*frames - 1.0).max(0.0);
        }

        // By the button, whatever the fighter does: a guard that follows a hit
        // while it is held is not a new one.
        if self.command.is_guard_held() {
            self.damage.guard_time += 1.0;
        } else {
            self.damage.guard_time = 0.0;
        }
    }

    /// Passive stamina regen or stamina-break recovery (`Mob::Func0EA5A0`),
    /// which goes on during hitstop.
    pub(crate) fn tick_stamina(&mut self) {
        let share_act = self.mob_action.action_id() - self.mob_action.bac().share_base;
        let can_regen = self.can_regen_stamina();
        let airborne = self.in_air();
        let is_idle = matches!(
            share_act,
            0x00 | 0x01 | 0xbe | 0xbf | 0xd3 | 0xd4 | 0xe0 | 0xe1 | 0x1c2 | 0x1c3
        );
        self.stats.tick_stamina(
            &mut self.stamina,
            self.max_stamina,
            1.0,
            can_regen,
            airborne,
            is_idle,
        );
    }

    /// Whether passive stamina regeneration runs this tick (`Mob::Func0EA5A0`).
    fn can_regen_stamina(&self) -> bool {
        if self.stats.ko || self.state.id.is_guard_state() || self.form_stops_recovery() {
            return false;
        }
        if matches!(
            self.state.id,
            MobStateId::Skill | MobStateId::Dead | MobStateId::LockSkill
        ) {
            return false;
        }
        if self.state.id == MobStateId::BoostDash {
            let act = self.mob_action.action_id() - self.mob_action.bac().share_base;
            return (0x0d..=0x14).contains(&act) || matches!(act, 0x2c4 | 0x2c7 | 0x2ca | 0x2cd);
        }
        // Also while it is being hit or thrown.
        true
    }

    /// Integrates active knockback push, airborne launch, or pull displacement
    /// for one 60 Hz tick (`mob_decomp.cpp:9551..9575`).
    pub(crate) fn damage_physics_step(&mut self) -> Vec3 {
        if self.damage.pull_active {
            // `Mob::ApplyPull` (`0x1400eafd0`)
            let origin = if self.damage.pull_in_air {
                self.position
            } else {
                self.feet()
            };
            let mut vel = (self.damage.pull_target - origin) * self.damage.pull_speed;
            if !self.damage.pull_in_air {
                vel.y = 0.0;
            }
            let decay = self.damage.pull_decay;
            let step = if (decay - 1.0).abs() > 1e-6 {
                let share = 1.0 - math::powf(decay, 1.0);
                vel * (share / (1.0 - decay))
            } else {
                vel
            };
            self.move_velocity = vel * decay;
            return step;
        }

        if self.damage.launch_active {
            // `mob_decomp.cpp:9554`: velocity += accel; clamp y >= -0.4
            let step = self.move_velocity * self.damage.speed() + self.damage.launch_accel * 0.5;
            self.move_velocity += self.damage.launch_accel;
            if self.move_velocity.y < AIR_DAMAGE_MAX_FALL {
                self.move_velocity.y = AIR_DAMAGE_MAX_FALL;
            }
            return step;
        }

        if self.damage.push_active {
            // `mob_decomp.cpp:9561`: slide by push_vel and decay each frame
            let step = self.damage.push_vel;
            self.damage.push_vel *= self.damage.push_decay;
            self.move_velocity = self.damage.push_vel;
            if self.damage.push_vel.length_squared() < 1e-6 {
                self.damage.push_vel = Vec3::ZERO;
                self.damage.push_active = false;
            }
            return step;
        }

        Vec3::ZERO
    }
}

impl BattleWorld {
    /// Resolves all hits collected in `self.hits` this tick (`Mob::vf70`,
    /// `Mob::vf75`, `Mob::vf76`), populating `self.resolved_hits`.
    pub(crate) fn resolve_hits(&mut self) {
        self.resolved_hits.clear();
        if self.hits.is_empty() {
            return;
        }

        // Grabs resolve before normal damage hits (`HitCheck.cpp:117..212`).
        let grabbed = self.resolve_grab_hits();

        // Snapshot hit list so we can mutate fighters cleanly in deterministic
        // victim-index order (`0..fighters.len()`).
        let hits: Vec<HitResult> = self.hits.clone();
        let fighter_count = self.fighters.len();

        for (victim_idx, &was_grabbed) in grabbed.iter().enumerate().take(fighter_count) {
            if was_grabbed {
                continue;
            }
            // The hit that counts is the one with the highest code, after the armour.
            let mut best: Option<(&HitResult, BdmSubEntry, TakenHit)> = None;
            let mut clears_recoverable = true;
            for hit in hits.iter().filter(|h| h.victim == victim_idx) {
                let Some(sub) = self.resolve_sub_entry(hit, victim_idx) else {
                    continue;
                };
                if sub.damage_type == damage_type::GRAB
                    && !self.fighters[victim_idx].is_countering()
                    && self.fighters[victim_idx].ready_dodge().is_none()
                {
                    continue;
                }
                let victim = &mut self.fighters[victim_idx];
                // A fighter that is finished on the ground no longer flinches.
                if !victim.in_air() && victim.stats.ko && sub.damage_type <= damage_type::NORMAL {
                    continue;
                }
                if !hit.by_itself && victim.damage.ignores(sub.damage_type) {
                    continue;
                }
                let mut taken = TakenHit {
                    code: sub.damage_type,
                    damage: self.provisional_damage(hit, victim_idx).unwrap_or(0.0),
                    recover_rate: sub.recover_rate(),
                    armored: false,
                    clears_recoverable,
                    without_stop: false,
                };
                if !hit.by_itself {
                    apply_armor(
                        &self.fighters[victim_idx],
                        sub.flags,
                        hit.shot.is_some(),
                        &mut taken,
                    );
                }
                if let Some(shot) = &hit.shot {
                    let victim = &mut self.fighters[victim_idx];
                    victim.meet_barrier(shot, hit.skill_slot, sub.flags, &mut taken);
                }
                // A grab that took nobody does nothing, unless it meets a counter or a dodge.
                if sub.damage_type == damage_type::GRAB
                    && !taken.armored
                    && self.fighters[victim_idx].ready_dodge().is_none()
                {
                    continue;
                }
                clears_recoverable = taken.clears_recoverable;
                if best.is_none_or(|(_, _, b)| {
                    b.code == damage_type::NO_REACTION_1D || b.code < taken.code
                }) {
                    if taken.code == damage_type::GUARD {
                        clears_recoverable = false;
                    }
                    best = Some((hit, sub, taken));
                }
            }

            let Some((hit, sub, mut taken)) = best else {
                continue;
            };
            taken.clears_recoverable = clears_recoverable;
            let is_blow = hit.shot.is_none() && !hit.by_itself;
            if is_blow && self.fighters[victim_idx].dodges_blows() {
                let second = self.rng.next_u32() & 1 != 0;
                let victim = &mut self.fighters[victim_idx];
                victim.damage.hit_dir = hit.direction;
                victim.stats.last_attacker = Some(hit.attacker);
                victim.dodge(second);
                continue;
            }
            if let Some(dodge) = self.dodge_of(hit, taken.code) {
                let second = self.rng.next_u32() & 1 != 0;
                let victim = &mut self.fighters[victim_idx];
                victim.damage.hit_dir = hit.direction;
                victim.stats.last_attacker = Some(hit.attacker);
                victim.dodge_for_stamina(dodge, second);
                continue;
            }
            // Only a dodge had to do with the grab.
            if taken.code == damage_type::GRAB && !taken.armored {
                continue;
            }
            if self.try_dual_blow(hit, &sub, &taken) {
                continue;
            }
            let resolved = self.apply_hit_to_victim(hit, sub, taken);
            if let Some(hit) = &hit.shot
                && let Some(shot) = self.shots.iter_mut().find(|s| s.id == hit.id)
            {
                shot.on_hit_reaction(resolved.guarded || resolved.super_armored);
            }
            self.resolved_hits.push(resolved);
        }
    }

    /// How the victim dodges the hit by itself, as with Ultra Instinct
    /// (`Mob::vf75`): basic attacks, throws and ki blasts that it does not
    /// guard.
    fn dodge_of(&self, hit: &HitResult, code: u16) -> Option<AutoDodge> {
        /// The strongest shot that can be dodged.
        const MAX_POWER: i16 = 0x5f;
        let victim = &self.fighters[hit.victim];
        let can_dodge = match &hit.shot {
            Some(shot) => shot.power <= MAX_POWER && hit.is_basic(),
            None => hit.is_basic() || code == damage_type::GRAB,
        };
        let is_open = code != damage_type::GUARD && victim.armor() != Some(8);
        (can_dodge && is_open && !hit.by_itself)
            .then(|| victim.ready_dodge())
            .flatten()
    }

    /// The hit's own version of its BDM entry, before the tables for special cases.
    fn first_sub_entry(&self, hit: &HitResult) -> Option<BdmSubEntry> {
        self.hit_bdm(hit)?
            .find(hit.bdm_entry_id as i32)?
            .sub_entries
            .get(hit.bdm_state as usize)
            .copied()
    }

    /// The damage of a hit. It stays that of the first entry when another table replaces it.
    fn provisional_damage(&self, hit: &HitResult, victim_idx: usize) -> Option<f32> {
        if hit.by_itself {
            // Without an attacker there is no attack value.
            return Some(0.0);
        }
        let sub = self.first_sub_entry(hit)?;
        let raw = Self::raw_hit_amount(hit, &sub, hit.bdm_state as usize);
        let attacker = self.fighters.get(hit.attacker)?;
        let damage = Self::compute_hit_damage(
            attacker,
            self.fighters.get(victim_idx)?,
            raw,
            hit.skill_slot,
            hit.shot.as_ref().map(|s| s.attack),
        );
        let what = SoulHit {
            slot: hit.skill_slot,
            is_charged: hit.special == Some(SpecialHit::ChargedKiBlast),
            is_guarded: hit.bdm_state as usize == state_index::GUARD,
        };
        Some(damage * self.soul_damage_rate(hit.attacker, victim_idx, what))
    }

    /// The BDM version that counts for `hit`: another table of the file takes over for the last
    /// hit or, if the entry has none for that, while the stamina is broken (`Mob::vf70`).
    pub(crate) fn resolve_sub_entry(
        &self,
        hit: &HitResult,
        victim_idx: usize,
    ) -> Option<BdmSubEntry> {
        self.hit_bdm(hit)?
            .find(self.counting_entry(hit, victim_idx)?)?
            .sub_entries
            .get(hit.bdm_state as usize)
            .copied()
    }

    /// The id of the BDM entry with that version.
    fn counting_entry(&self, hit: &HitResult, victim_idx: usize) -> Option<i32> {
        let sub = self.first_sub_entry(hit)?;
        let victim = self.fighters.get(victim_idx)?;
        let table = if sub.last_hit_table() >= 0 {
            (victim.health - self.provisional_damage(hit, victim_idx)? <= 0.0)
                .then(|| sub.last_hit_table())
        } else {
            (sub.break_table() >= 0 && victim.stats.is_stamina_broken()).then(|| sub.break_table())
        };
        // A table that the file does not have leaves the first entry.
        let bdm = self.hit_bdm(hit)?;
        Some(
            table
                .map(i32::from)
                .filter(|id| bdm.find(*id).is_some())
                .unwrap_or(hit.bdm_entry_id as i32),
        )
    }

    fn raw_hit_amount(hit: &HitResult, sub: &BdmSubEntry, kind: usize) -> f32 {
        let bac_part = if kind == state_index::GUARD {
            hit.guard_damage_bac
        } else {
            hit.damage_bac
        };
        f32::from(bac_part) + f32::from(sub.damage_amount)
    }

    /// `Mob::vf28` for the attacker and `Mob::vf70` for the victim: which of
    /// the attack and defence values count depends on what the hit belongs to:
    /// a skill's kind, or a blow. A shot brings its attack value along
    /// (`shot_attack`); outside of skills it meets a defence of its own.
    fn compute_hit_damage(
        attacker: &Fighter,
        victim: &Fighter,
        raw: f32,
        skill_slot: i32,
        shot_attack: Option<f32>,
    ) -> f32 {
        const KI_BLAST_SLOT: i32 = 7;
        let rates = &victim.stats.defense_scale;
        let skill_rate = attacker.rate_for(rates, skill_slot);
        let (value, rate) = match shot_attack {
            Some(value) if matches!(skill_slot, -1 | KI_BLAST_SLOT) => {
                (value, rates.basic_ki_blast)
            }
            Some(value) => (value, skill_rate),
            None => (attacker.blow_attack(skill_slot), skill_rate),
        };
        // Some Super Souls take off more than there is.
        let damage = calc_damage(value, raw, victim.stats.defense) * rate;
        (damage * victim.assisted.defence).max(0.0)
    }

    fn apply_hit_to_victim(
        &mut self,
        hit: &HitResult,
        sub: BdmSubEntry,
        taken: TakenHit,
    ) -> ResolvedHit {
        let attacker_idx = hit.attacker;
        let victim_idx = hit.victim;
        let kind = hit.bdm_state as usize;
        let TakenHit {
            code,
            mut damage,
            recover_rate,
            armored,
            clears_recoverable,
            without_stop,
        } = taken;

        let bdm_entry_id = self
            .counting_entry(hit, victim_idx)
            .unwrap_or(hit.bdm_entry_id as i32);
        let raw = self
            .first_sub_entry(hit)
            .map_or(0.0, |first| Self::raw_hit_amount(hit, &first, kind));
        let stamina_rate = self.fighters[attacker_idx].stats.stamina_attack_scale
            * self.fighters[victim_idx].stats.stamina_defense_scale;
        let stamina_cost = (f32::from(sub.damage_special) + f32::from(hit.ki_bac)) * stamina_rate;

        let attacker_facing = self.fighters[attacker_idx].facing;
        // `Mob +0x54 & 0x400`: an attacker that was thrown into the victim passes its way on.
        let a = &self.fighters[attacker_idx];
        let attacker_thrown = thrown_velocity(a);

        // Snapshot of the hit (`Mob::Func0E6AA0`).
        self.fighters[victim_idx].note_blow_of(hit, &sub, code);

        // Just Guard: a guard hit in the first twelve frames of putting the guard up.
        let v = &self.fighters[victim_idx];
        let share_act = v.mob_action.action_id() - v.mob_action.bac().share_base;
        let in_time = matches!(share_act, 0x36 | 0x39)
            && v.damage.guard_time > 0.0
            && v.damage.guard_time <= JUST_GUARD_WINDOW_FRAMES;
        let just_guards = sub.flags & hit_flags::UNBLOCKABLE == 0
            && matches!(code, damage_type::GUARD | damage_type::GUARD_BREAK)
            && (in_time || v.just_guards_by_itself(kind == state_index::GUARD));

        let mut ko = false;
        if !just_guards {
            let v = &mut self.fighters[victim_idx];
            if sub.flags & hit_flags::HEAL != 0 {
                v.stats.heal(&mut v.health, v.max_health, damage);
                damage = 0.0;
            } else {
                if sub.flags & hit_flags::SHARE_HP != 0 {
                    damage = (v.health - (1.0 - raw * 0.01) * v.max_health).max(0.0);
                }
                ko = v.take_damage(damage, recover_rate, clears_recoverable);
                v.soul_held_hit();
            }
        }

        let mut next_state = damage_type_to_state(code, &self.fighters[victim_idx]);
        let invuln = self.fighters[victim_idx].armor();

        // `Mob::SetInvincibleTime`. The hit's own time wins, also when it is shorter.
        let is_new_kind = sub.damage_type != code && !without_stop;
        if is_new_kind
            || !matches!(
                code,
                damage_type::NONE | damage_type::NO_REACTION_1D | damage_type::REFLECT
            )
        {
            self.fighters[victim_idx].be_invincible_after(&sub);
        }

        {
            let v = &mut self.fighters[victim_idx];
            let gain = raw * v.stats.ki_gain_rate * victim_ki_share(invuln, next_state);
            crate::mob_stats::MobStats::add_ki(&mut v.ki, v.max_ki, gain);
        }

        // Attacker Ki gain (`Mob::vf75` line 8459: normal attacks only, skill_slot < 0).
        // Shots: unless their fighter is in a super or ultimate by now.
        let a = &mut self.fighters[attacker_idx];
        if !hit.by_itself {
            a.shooting.links.push(hit.skill_slot);
        }
        let gains = match hit.shot {
            _ if hit.by_itself => false,
            Some(_) => !(0..=5).contains(&a.mob_action.active_skill_slot()),
            None => hit.skill_slot < 0,
        };
        if gains {
            let gain = raw * a.stats.ki_gain_rate * 0.125;
            crate::mob_stats::MobStats::add_ki(&mut a.ki, a.max_ki, gain);
        }

        // What the attacker learns: its hit was held off, or it landed.
        let held_off =
            kind == state_index::GUARD || next_state == Some(MobStateId::DamageGuard) || armored;
        if hit.by_itself {
            // Nobody to learn it.
        } else if held_off {
            self.fighters[attacker_idx].damage.hit_guarded = true;
        } else if code > 0 {
            self.fighters[attacker_idx].damage.hit_landed = true;
        }

        if armored && sub.flags & hit_flags::NO_COUNTER == 0 {
            let v = &mut self.fighters[victim_idx];
            v.damage.hit_held_off = true;
            if hit.shot.is_some() {
                v.shooting.caught = true;
            } else {
                v.damage.blow_caught = true;
            }
        }

        if just_guards {
            for (fighter, frames) in [(attacker_idx, sub.hit_stop), (victim_idx, sub.remote_time)] {
                self.fighters[fighter]
                    .damage
                    .raise_hitstop(f32::from(frames));
            }
            return ResolvedHit {
                skill_slot: hit.skill_slot,
                ..self.apply_just_guard(hit, bdm_entry_id)
            };
        }

        // The damage and the number of the hits of a combo.
        {
            let stats = &mut self.fighters[victim_idx].stats;
            if sub.flags & hit_flags::HEAL == 0 {
                stats.last_damage = damage;
                if stats.combo_count >= 1 {
                    stats.combo_damage += damage;
                } else {
                    stats.combo_damage = damage;
                }
            }
            if next_state.is_some_and(|s| s != MobStateId::DamageGuard)
                && !(armored && matches!(invuln, Some(5 | 0x15)))
            {
                stats.combo_count += 1;
            }
        }

        // Without stamina left the guard breaks.
        if takes_stamina(&self.fighters[victim_idx], armored, next_state) {
            let v = &mut self.fighters[victim_idx];
            let broken = v.stats.is_stamina_broken();
            if !broken && v.stats.drain_stamina(&mut v.stamina, stamina_cost) {
                next_state = Some(MobStateId::GuardBreak);
            }
        }
        if next_state.is_some_and(|state| self.fighters[victim_idx].keeps_state(state, &sub)) {
            next_state = None;
        }
        let guard_broken = next_state == Some(MobStateId::GuardBreak);
        let guarded = held_off && !armored;

        // Such armour takes each hitbox of the action only once (`Mob::vf75`, flag 0x100).
        if armored && matches!(invuln, Some(0x11 | 0x12)) && !hit.by_itself {
            self.fighters[attacker_idx].mob_action.spend_hitboxes();
        }

        // Hitstop & slow-motion (`Mob::vf75` & `Mob::vf76`).
        // A counter of kind 7 ends any instead, so that its answer comes at once.
        let stops = invuln != Some(invuln_type::COUNTER_NO_STOP);
        if stops {
            if !hit.by_itself {
                let attacker = &mut self.fighters[attacker_idx].damage;
                if !without_stop {
                    attacker.raise_hitstop(f32::from(sub.hit_stop));
                }
                attacker.raise_slow(
                    f32::from(sub.attacker_slow_frames()),
                    sub.attacker_slow_rate(),
                );
            }
            if !without_stop {
                self.fighters[victim_idx]
                    .damage
                    .raise_hitstop(f32::from(sub.remote_time));
            }
        } else {
            self.fighters[attacker_idx].damage.hitstop_frames = 0.0;
            self.fighters[attacker_idx].damage.clear_slow();
        }

        // Some hits make the victim lose its lock-on target (`Mob::vf76`).
        if sub.flags & hit_flags::CLEAR_LOCK != 0 {
            self.fighters[victim_idx].lock_on = None;
        }

        // Transition victim into reaction state and initialize knockback physics.
        if let Some(target_state) = next_state {
            let terrain = &self.terrain;
            self.fighters[victim_idx].enter_damage_state(
                target_state,
                &sub,
                hit.origin,
                attacker_facing,
                attacker_thrown,
                terrain,
            );
        }
        let can_be_candy = !matches!(invuln, Some(0x11..=0x13));
        // `Mob::vf76` leaves it out for what a barrier has stopped.
        if code != damage_type::REFLECT {
            self.fighters[victim_idx].apply_hit_status(&sub, can_be_candy);
        }
        // After the change of state, which ends the slow motion of earlier hits.
        if stops {
            self.fighters[victim_idx]
                .damage
                .raise_slow(f32::from(sub.victim_slow_frames()), sub.victim_slow_rate());
        } else {
            self.fighters[victim_idx].damage.clear_slow();
        }

        let has_reaction = !matches!(
            sub.damage_type,
            damage_type::NONE | damage_type::NO_REACTION_1D
        );
        ResolvedHit {
            attacker: attacker_idx,
            victim: victim_idx,
            hit_id: hit.hit_id,
            bdm_entry_id,
            damage,
            guarded,
            just_guarded: false,
            guard_broken,
            super_armored: armored,
            reflected: code == damage_type::REFLECT,
            ko,
            next_state,
            // 0x14004f0e0.
            special: hit
                .special
                .filter(|_| has_reaction && kind != state_index::GUARD),
            skill_slot: if has_reaction { hit.skill_slot } else { -1 },
            source: hit.into(),
        }
    }

    /// `Mob::Func0E7460` + `Mob::Func0D9390` + `MobShareStateJustGuard`:
    /// resolves a Just Guard of the victim of `hit` against its attacker.
    fn apply_just_guard(&mut self, hit: &HitResult, bdm_entry_id: i32) -> ResolvedHit {
        let (attacker_idx, victim_idx) = (hit.attacker, hit.victim);
        let victim_pos = self.fighters[victim_idx].position;
        let attacker_pos = self.fighters[attacker_idx].position;
        let self_guards_again = self.fighters[victim_idx].state.id == MobStateId::JustGuard;

        // Attacker first (`Mob::Func0D9390`), unless an earlier one still slows it: slow for 30
        // frames, except in the moves 360 to 362, pushed back from up to 3 m, 100 stamina less.
        // One that shot is spared all of it, and some armour keeps the stamina.
        let mut attacker_guard_broken = false;
        let a = &mut self.fighters[attacker_idx];
        if self_guards_again {
            // The defender is still in the state of the last one.
        } else if hit.shot.is_some() {
            a.damage.shot_just_guarded = true;
        } else if !(a.damage.cancel_locked && a.mob_action.has_rate_override()) {
            let rate = if matches!(a.mob_action.action_id(), 360..=362) {
                1.0
            } else {
                JUST_GUARD_ATTACKER_SLOW_RATE
            };
            a.mob_action
                .set_rate_override(rate, JUST_GUARD_ATTACKER_SLOW_FRAMES);
            let away = attacker_pos - victim_pos;
            if away.length_squared() <= 9.0 {
                a.damage.set_push(away.normalize_or_zero() * 0.5, 0.6);
            }
            if !a.stats.is_stamina_broken()
                && !matches!(a.armor(), Some(0x11..=0x13))
                && a.stats
                    .drain_stamina(&mut a.stamina, JUST_GUARD_ATTACKER_STAMINA_LOSS)
            {
                a.change_state(MobStateId::GuardBreak);
                attacker_guard_broken = true;
            }
            a.damage.cancel_locked = true;
        }

        // Then the defender (`+100` ki, 20 frames without hits, 4 frames of freeze).
        if !self_guards_again {
            self.fighters[victim_idx].change_state(MobStateId::JustGuard);
        }

        ResolvedHit {
            attacker: attacker_idx,
            victim: victim_idx,
            hit_id: hit.hit_id,
            bdm_entry_id,
            damage: 0.0,
            guarded: true,
            just_guarded: true,
            guard_broken: attacker_guard_broken,
            super_armored: false,
            reflected: false,
            ko: false,
            next_state: Some(MobStateId::JustGuard),
            special: None,
            skill_slot: -1,
            source: hit.into(),
        }
    }
}

impl Fighter {
    /// `Mob::Func0E6AA0`: keeps what the reaction to a hit goes by.
    pub(crate) fn note_blow_of(&mut self, hit: &HitResult, sub: &BdmSubEntry, code: u16) {
        let damage = &mut self.damage;
        damage.hit_dir = hit.direction;
        damage.last_bdm_type = code;
        damage.last_bdm_flags = sub.flags;
        damage.last_bdm_launch = Vec3::from(sub.launch);
        damage.last_bdm_gravity = sub.launch_accel_y;
        damage.last_bdm_status_time = sub.status_time;
        damage.last_bdm_mash = sub.mash;
        damage.last_bdm_flight_frames = f32::from(sub.knockback_delay());
        damage.last_bdm_steer_weight = f32::from(sub.throw_steer_weight()) * 0.01;
        if code != damage_type::NONE {
            damage.knockback_delay = f32::from(sub.knockback_delay());
            damage.recovery_lock = f32::from(sub.recovery_lock());
            damage.down_lock = f32::from(sub.down_lock());
            damage.ground_bounce_lock = f32::from(sub.ground_bounce_lock());
            damage.vanish_lock = f32::from(sub.vanish_lock());
        }
        damage.note_blow(hit.skill_slot, hit.shot.is_some());
        self.stats.last_attacker = (!hit.by_itself).then_some(hit.attacker);
    }

    /// The time in which nothing else hits, from the hit before.
    pub(crate) fn be_invincible_after(&mut self, sub: &BdmSubEntry) {
        self.damage.invincible_frames = if sub.invincible_time >= 0 {
            f32::from(sub.invincible_time)
        } else {
            DEFAULT_HIT_INVINCIBLE_FRAMES
        };
    }

    /// Nothing throws, pushes or pulls it any more.
    pub(crate) fn lose_throw(&mut self) {
        self.damage.push_active = false;
        self.damage.launch_active = false;
        self.damage.pull_active = false;
        self.damage.hit_wall_normal = None;
        self.damage.ceiling_hit = false;
    }

    /// Whichever of `rates` counts for blows of this fighter's skill in `slot`,
    /// or outside of skills (-1).
    fn rate_for(&self, rates: &HitRates, slot: i32) -> f32 {
        if slot < 0 {
            return rates.basic_melee;
        }
        let bac = self.mob_action.active_bac();
        match bac.skill_info.get(slot as usize) {
            Some(Some(skill)) if skill.is_ki_blast => rates.ki_blast_super,
            _ => rates.strike_super,
        }
    }

    /// `Mob::vf28`: the attack value of a blow.
    pub(crate) fn blow_attack(&self, skill_slot: i32) -> f32 {
        let rate = self.rate_for(&self.stats.attack_scale, skill_slot);
        self.stats.attack_melee * rate * self.assisted.attack
    }

    /// `Mob::vf29`: the attack value of a shot that starts now.
    pub(crate) fn shot_attack(&self) -> f32 {
        const KI_BLAST_SLOT: i32 = 7;
        let value = self.stats.attack_ki * self.assisted.attack;
        let rates = &self.stats.attack_scale;
        if !matches!(self.state.id, MobStateId::Skill | MobStateId::LockSkill) {
            return value;
        }
        match self.mob_action.active_skill_slot() {
            -1 | KI_BLAST_SLOT => value * rates.basic_ki_blast,
            slot => value * self.rate_for(rates, slot),
        }
    }

    /// Transitions into `target_state` and sets up push / launch / pull physics
    /// from `sub`. `hit_origin` is [`HitResult::origin`].
    pub(crate) fn enter_damage_state(
        &mut self,
        target_state: MobStateId,
        sub: &BdmSubEntry,
        hit_origin: Vec3,
        attacker_facing: Vec3,
        attacker_thrown: Option<Vec3>,
        terrain: &Terrain,
    ) {
        self.lose_throw();

        self.change_state(target_state);

        // `Mob::ChangeState`: some hits pull the victim to where the hitbox was, for a beam to
        // its head. The game stores how long that takes and never looks at it.
        if matches!(
            target_state,
            MobStateId::Damage | MobStateId::DamageAir | MobStateId::DamageGuard
        ) && sub.flags & hit_flags::PULL != 0
            && sub.push_speed != 0.0
        {
            self.damage.pull_active = true;
            self.damage.pull_target = hit_origin;
            self.damage.pull_speed = sub.push_speed;
            self.damage.pull_decay = sub.push_decay;
            self.damage.pull_in_air = self.in_air();
        }

        // Standing damage / guard / stagger / guard break: horizontal push slide.
        if matches!(
            target_state,
            MobStateId::Damage
                | MobStateId::DamageGuard
                | MobStateId::YorokeDamage
                | MobStateId::GuardBreak
        ) && !self.damage.pull_active
            && sub.push_speed.abs() > 1e-5
        {
            // `Mob::ChangeState`: shorter for a hit from above or below.
            let flat = self.damage.hit_dir.with_y(0.0);
            let decay = if sub.push_decay > 0.0 {
                sub.push_decay
            } else {
                0.85
            };
            self.damage.set_push(flat * sub.push_speed, decay);
        }

        // Airborne launch states (`DamageAir`, `BlowDown`, `FloatDown`):
        // initialize launch velocity & gravity (`MobStateUtil::ReadVelocity`).
        if target_state.is_air_damage_state() || target_state == MobStateId::DualStarterDamage {
            let (vel, accel) =
                calc_throw_velocity(self, Some(attacker_facing), attacker_thrown, Some(terrain));
            self.move_velocity = vel;
            self.damage.launch_active = true;
            self.damage.air_saved_accel = accel;
            self.damage.air_delay_accel = Vec3::new(0.0, self.damage.last_bdm_gravity, 0.0);
            self.damage.launch_accel = if self.damage.knockback_delay > 0.0 {
                self.damage.air_delay_accel
            } else {
                accel
            };
        }
    }

    /// Wall-down falling velocity step (`MobShareStateWallDown::OnPostUpdate`).
    pub(crate) fn wall_fall_step(&self, elapsed_seconds: f32) -> Vec3 {
        let frames = elapsed_seconds * 60.0;
        let g = DEFAULT_LAUNCH_GRAVITY;
        let vy = (g * frames).max(-0.2);
        Vec3::new(0.0, vy + 0.5 * g, 0.0) * (FIXED_DT * 60.0)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use toki_formats::bac::{
        BacFile, BacFunction, BacInvulnerability, BacItemHeader, BacTypeItems,
    };
    use toki_formats::bdm::{BDM_ENTRY_SIZE, BDM_SUB_ENTRY_COUNT, BDM_SUB_ENTRY_SIZE, BdmFile};

    use super::*;
    use crate::FIGHTER_HALF_HEIGHT;
    use crate::command::CommandResult;
    use crate::command::{BcmSet, FlickAssist};
    use crate::input::{PlayerInput, buttons as btn};
    use crate::mob_action::{BacSet, SkillInfo, slot};
    use crate::pad::PadLayout;
    use crate::rollback::SyncTest;
    use crate::scenario::{BcmSpec, ScriptedInputs, build_bcm, demo_bac, demo_bac_set, demo_stage};
    use crate::terrain::Terrain;
    use toki_formats::chara_stats::{BattleSetting, CharaStats};

    /// Helper to build a synthetic BDM file where every entry's sub-entries
    /// can be customized via `fill(entry_id, sub_idx, raw_sub)`.
    pub(crate) fn build_bdm(
        count: usize,
        mut fill: impl FnMut(usize, usize, &mut [u8]),
    ) -> BdmFile {
        let mut b = vec![0u8; 0x10 + count * BDM_ENTRY_SIZE];
        b[0..4].copy_from_slice(b"#BDM");
        b[8..12].copy_from_slice(&(count as u32).to_le_bytes());
        b[12..16].copy_from_slice(&0x10u32.to_le_bytes());
        for id in 0..count {
            let o = 0x10 + id * BDM_ENTRY_SIZE;
            b[o..o + 4].copy_from_slice(&(id as u32).to_le_bytes());
            for k in 0..BDM_SUB_ENTRY_COUNT {
                let s = o + 4 + k * BDM_SUB_ENTRY_SIZE;
                // Default `-1` for last_hit_table (+0x4C), invincible (+0x50),
                // camera_kind (+0x68), break_table (+0x70).
                b[s + 0x4C..s + 0x4E].copy_from_slice(&(-1i16).to_le_bytes());
                b[s + 0x50..s + 0x52].copy_from_slice(&(-1i16).to_le_bytes());
                b[s + 0x68] = 0xFF;
                b[s + 0x70..s + 0x72].copy_from_slice(&(-1i16).to_le_bytes());
                fill(id, k, &mut b[s..s + BDM_SUB_ENTRY_SIZE]);
            }
        }
        BdmFile::parse(&b).expect("synthetic BDM parses")
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_sub(
        raw: &mut [u8],
        dmg_type: u16,
        damage: u16,
        stamina_dmg: u16,
        push: f32,
        decay: f32,
        hit_stop: i16,
        victim_stop: i16,
        launch: [f32; 3],
        grav: f32,
        flags: u32,
    ) {
        raw[0x00..0x02].copy_from_slice(&dmg_type.to_le_bytes());
        raw[0x04..0x06].copy_from_slice(&damage.to_le_bytes());
        raw[0x06..0x08].copy_from_slice(&stamina_dmg.to_le_bytes());
        raw[0x28..0x2C].copy_from_slice(&push.to_le_bytes());
        raw[0x2C..0x30].copy_from_slice(&decay.to_le_bytes());
        raw[0x30..0x32].copy_from_slice(&hit_stop.to_le_bytes());
        raw[0x32..0x34].copy_from_slice(&victim_stop.to_le_bytes());
        raw[0x3C..0x40].copy_from_slice(&launch[0].to_le_bytes());
        raw[0x40..0x44].copy_from_slice(&launch[1].to_le_bytes());
        raw[0x44..0x48].copy_from_slice(&launch[2].to_le_bytes());
        raw[0x48..0x4C].copy_from_slice(&grav.to_le_bytes());
        raw[0x64..0x68].copy_from_slice(&flags.to_le_bytes());
    }

    pub(crate) fn combat_world(bdm: BdmFile, edit_bac: impl FnOnce(&mut BacFile)) -> BattleWorld {
        let mut set = demo_bac_set();
        let mut bac = demo_bac();
        edit_bac(&mut bac);
        set.slots[slot::CHARA] = Some(bac);
        set.chara_bdm = Some(bdm);
        let set = Arc::new(set);

        let mut w = BattleWorld::new_training_arena();
        for (i, f) in w.fighters.iter_mut().enumerate() {
            f.position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, -1.1 * i as f32);
            f.facing = if i == 0 { Vec3::NEG_Z } else { Vec3::Z };
            f.set_bac(Arc::clone(&set));
            f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        }
        w
    }

    #[test]
    fn a_hit_from_behind_keeps_its_strength_and_turns_its_sides() {
        let turned = |flags: u32, hit_dir: Vec3| {
            let mut flags = flags;
            let back = adjust_damage_reaction_flags(&mut flags, Vec3::Z, hit_dir);
            (flags, back)
        };
        // Pushed back by a hit from the front, forward by one from behind.
        let (front, behind) = (Vec3::NEG_Z, Vec3::Z);
        assert_eq!(turned(0x89, front), (0x89, false));
        assert_eq!(turned(0x91, behind), (0x11, true));
        assert_eq!(turned(0x111, behind), (0x211, false));
        assert_eq!(turned(0x211, behind), (0x111, false));
        // From the sides one of the two sideways hits ends up at the back.
        for side in [Vec3::X, Vec3::NEG_X] {
            assert_ne!(turned(0x111, side).1, turned(0x211, side).1);
            assert!(!turned(0x91, side).1);
        }
        // Defaults: every part, every strength, front; other bits stay.
        assert_eq!(turned(0x40, front), (0xff, false));
    }

    #[test]
    fn a_fighters_stats_scale_its_gauges_and_hits() {
        let rates = |basic_melee| HitRates {
            basic_melee,
            ..HitRates::ONE
        };
        let chara = |attack, defence| CharaStats {
            health: 4500.0,
            ki: 1000.0,
            ki_gain: 0.5,
            stamina: 900.0,
            stamina_recovery_move: 0.1,
            stamina_recovery_air: 0.2,
            stamina_recovery_ground: 0.3,
            stamina_attack: 1.0,
            stamina_defence: 1.0,
            attack: rates(attack),
            defence: rates(defence),
            ground_speed: 1.0,
            air_speed: 1.0,
            boost_speed: 1.0,
            boost_start_speed: 1.0,
            revive_health: 30.0,
            revive_energy: 1440.0,
            revive_speed: 3.0,
            assist: None,
            stamina_break: 8.0,
            buff_time: 1.0,
        };
        let setting = BattleSetting {
            max_stamina: 1500.0,
            sleep_hit: 0,
            break_rate: 1.5,
            slow: -0.2,
            candy_seconds: 5.0,
            poison: 0.15,
        };
        let bdm = build_bdm(64, |_, _, raw| {
            let normal = damage_type::NORMAL;
            write_sub(raw, normal, 400, 0, 0.0, 0.0, 0, 0, [0.0; 3], 0.0, 0);
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].set_stats(&chara(3.0, 1.0), &setting);
        w.fighters[1].set_stats(&chara(1.0, 0.5), &setting);
        for f in &w.fighters {
            assert_eq!((f.health, f.ki, f.stamina), (4500.0, 0.0, 900.0));
        }
        w.fighters[0].enter_skill(20, &Default::default());
        for _ in 0..40 {
            w.step(&[PlayerInput::default(); 2]);
        }
        assert_eq!(w.fighters[1].health, 4500.0 - 400.0 * 3.0 * 0.5);
        // Ki goes by the hit's own amount, not by the damage it did.
        assert_eq!((w.fighters[0].ki, w.fighters[1].ki), (25.0, 50.0));

        // Halfway from 300 to the most stamina, a break lasts a quarter longer.
        let f = &mut w.fighters[0];
        f.stats.start_stamina_break(-1.0, &mut f.stamina, 900.0);
        assert!((f.stats.stamina_break_frames - 8.0 * 1.25 * 60.0).abs() < 1e-3);
    }

    #[test]
    fn a_pull_goes_to_the_hitbox_not_to_the_attacker() {
        let bdm = build_bdm(64, |_, _, raw| {
            let (normal, pull) = (damage_type::NORMAL, hit_flags::PULL);
            write_sub(raw, normal, 9, 0, 0.2, 0.9, 0, 0, [0.0; 3], 0.0, pull);
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].enter_skill(20, &Default::default());
        while w.hits.is_empty() {
            assert!(w.tick < 40, "no hit");
            w.step(&[PlayerInput::default(); 2]);
        }
        let origin = w.hits[0].origin;
        let damage = &w.fighters[1].damage;
        assert!(damage.pull_active);
        assert_eq!(damage.pull_target, origin);
        // As far as a beam reaches: a fifth of what is left each tick, and not past it.
        w.fighters[0].position.z += 20.0;
        w.fighters[1].position = Vec3::new(origin.x, FIGHTER_HALF_HEIGHT, origin.z - 1.0);
        for i in 1..=5 {
            w.step(&[PlayerInput::default(); 2]);
            let left = origin.z - w.fighters[1].position.z;
            assert!((left - math::powf(0.8, i as f32)).abs() < 1e-3, "{left}");
        }
    }

    /// Function items of an action: kind, first frame, length, value.
    fn functions(items: &[(u16, i16, i16, f32)]) -> BacTypeItems {
        let item = |&(func_type, start_time, duration, value)| BacFunction {
            hdr: BacItemHeader {
                start_time,
                duration,
                unk04: 0,
                cond_flags: 0,
            },
            func_type,
            unk0a: 0,
            params: [value, 0.0, 0.0, 0.0, 0.0],
        };
        BacTypeItems::Function(items.iter().map(item).collect())
    }

    #[test]
    fn a_skill_charges_ki_while_its_button_is_held() {
        // Super 1's file: its first action gives a point of ki per frame in a
        // loop that ends with the button, or once the bar is full.
        let mut skill = build_bcm(&[
            BcmSpec {
                child: Some(1),
                ..Default::default()
            },
            BcmSpec {
                buttons: btn::SUPER1,
                receiver: 5,
                bac: 0,
                ..Default::default()
            },
        ]);
        skill.entries[1].loop_mode = 2;
        skill.entries[1].cancel_flags = 0x4000;
        let mut bac = demo_bac();
        bac.entries[0]
            .types
            .push(functions(&[(0, 5, 10, 0.0), (4, 5, 10, -1.0)]));

        let run = |held: usize, max_ki: f32| {
            let mut w = combat_world(BdmFile::default(), |_| {});
            let f = &mut w.fighters[0];
            let mut set = BacSet::clone(f.mob_action.bac());
            set.slots[slot::SKILL0] = Some(bac.clone());
            f.set_bac(Arc::new(set));
            let mut commands = BcmSet::with_base(build_bcm(&[BcmSpec::default()]));
            commands.skills[0] = Some(skill.clone());
            f.set_bcm(Arc::new(commands));
            f.max_ki = max_ki;
            f.ki = 0.0;
            let (mut last, mut first) = (0, None);
            for tick in 0..200 {
                let buttons = match tick {
                    0 => btn::SKILL_MOD,
                    _ if tick < held => btn::SKILL_MOD | btn::LIGHT,
                    _ => 0,
                };
                let input = PlayerInput {
                    buttons,
                    ..Default::default()
                };
                w.step(&[input, PlayerInput::default()]);
                if w.fighters[0].mob_action.active_skill_slot() == 0 {
                    first.get_or_insert(tick);
                    last = tick;
                }
            }
            let f = &w.fighters[0];
            (f.ki, last - first.expect("the skill starts"))
        };
        let (tapped, short) = run(3, 1000.0);
        assert_eq!(tapped, 10.0);
        let (held, long) = run(100, 1000.0);
        assert!((90.0..110.0).contains(&held), "{held}");
        assert!(long > short + 70, "{long} after {short}");
        // A full bar ends it even though the button is down.
        let (full, ticks) = run(200, 30.0);
        assert_eq!(full, 30.0);
        assert!((short..long).contains(&ticks), "{ticks}");
    }

    #[test]
    fn a_skills_kind_picks_its_damage_values() {
        let mut w = combat_world(BdmFile::default(), |_| {});
        let f = &mut w.fighters[0];
        f.stats.attack_melee = 100.0;
        f.stats.attack_scale = HitRates {
            basic_melee: 1.0,
            strike_super: 2.0,
            ki_blast_super: 3.0,
            ..HitRates::ONE
        };
        let mut set = BacSet::clone(f.mob_action.bac());
        for (index, is_ki_blast) in [(0, false), (1, true)] {
            set.skill_info[index] = Some(SkillInfo {
                name: String::new(),
                is_ki_blast,
                has_hold_effect: false,
                ..Default::default()
            });
        }
        f.set_bac(Arc::new(set));
        let (a, b) = (&w.fighters[0], &w.fighters[1]);
        let damage = |slot| BattleWorld::compute_hit_damage(a, b, 100.0, slot, None);
        assert_eq!(damage(0), damage(-1) * 2.0);
        assert_eq!(damage(1), damage(-1) * 3.0);
    }

    #[test]
    fn a_held_ki_blast_button_shows_until_it_is_let_go() {
        use crate::input::{PlayerInput, buttons};
        let shown = |has_hold_effect| {
            let mut w = combat_world(BdmFile::default(), |_| {});
            let f = &mut w.fighters[0];
            let mut set = BacSet::clone(f.mob_action.bac());
            set.skill_info[7] = Some(SkillInfo {
                name: String::new(),
                is_ki_blast: true,
                has_hold_effect,
                ..Default::default()
            });
            f.set_bac(Arc::new(set));
            let mut step = |buttons| {
                w.step(&[PlayerInput {
                    buttons,
                    ..PlayerInput::default()
                }]);
                w.fighters[0].shows_ki_blast_hold()
            };
            [
                step(0),
                step(buttons::KIBLAST),
                step(buttons::KIBLAST),
                step(0),
            ]
        };
        assert_eq!(shown(true), [false, true, true, false]);
        assert_eq!(shown(false), [false; 4], "not every ki blast has it");
    }

    #[test]
    fn stamina_comes_back_by_what_the_fighter_does() {
        let gain = |state, action, airborne| {
            let mut w = combat_world(BdmFile::default(), |_| {});
            let f = &mut w.fighters[0];
            f.stats.stamina_regen_move = 1.0;
            f.stats.stamina_regen_air_idle = 2.0;
            f.stats.stamina_regen_ground_idle = 3.0;
            f.stamina = 100.0;
            f.play(action);
            f.state.id = state;
            f.airborne = airborne;
            f.air_lock = false;
            f.tick_stamina();
            f.stamina - 100.0
        };
        assert_eq!(gain(MobStateId::Fw, 0, false), 3.0);
        assert_eq!(gain(MobStateId::Fw, 1, true), 2.0);
        assert_eq!(gain(MobStateId::Run, 2, false), 1.0);
        assert_eq!(gain(MobStateId::Damage, 2, false), 1.0);
        assert_eq!(gain(MobStateId::Skill, 2, false), 0.0);
        assert_eq!(gain(MobStateId::Guard, 2, false), 0.0);
        assert_eq!(gain(MobStateId::GuardBreak, 2, false), 0.0);
    }

    #[test]
    fn free_attacks_give_ki() {
        let enter = |receiver_type, ki_cost: u32| {
            let mut w = combat_world(BdmFile::default(), |_| {});
            let f = &mut w.fighters[0];
            f.stats.ki_gain_rate = 4.0;
            f.ki = 100.0;
            let mut entry = crate::scenario::demo_bcm().entries[0];
            entry.receiver_type = receiver_type;
            entry.aux_3c = [0, ki_cost, 0, 0];
            let result = CommandResult {
                resolved: Some(entry),
                ..Default::default()
            };
            f.enter_skill(20, &result);
            f.ki
        };
        assert_eq!(enter(0, 0), 104.0);
        assert_eq!(enter(3, 0), 100.0);
        assert_eq!(enter(0, 10), 90.0);
    }

    #[test]
    fn calc_damage_combo_ki_and_reset_on_neutral() {
        assert_eq!(calc_damage(100.0, 500.0, 0.0), 500.0);
        assert_eq!(calc_damage(150.0, 400.0, 100.0), 500.0);
        assert_eq!(calc_damage(50.0, 100.0, 100.0), 0.0);

        let bdm = build_bdm(64, |_, k, raw| {
            let dt = if k == state_index::GUARD {
                damage_type::GUARD
            } else {
                damage_type::NORMAL
            };
            write_sub(raw, dt, 400, 50, 0.25, 0.8, 4, 4, [0.0; 3], 0.0, 0x82);
            // Recoverable share = 0.25
            raw[0x08..0x0C].copy_from_slice(&0.25f32.to_le_bytes());
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].ki = 0.0;
        w.fighters[1].ki = 0.0;
        let hp0 = w.fighters[1].health;

        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_damage = false;
        let mut saw_hitstop = false;
        for _ in 0..40 {
            w.step(&[PlayerInput::default(); 2]);
            if w.fighters[1].state.id == MobStateId::Damage {
                saw_damage = true;
            }
            if w.fighters[0].damage.in_hitstop && w.fighters[1].damage.in_hitstop {
                saw_hitstop = true;
            }
        }
        assert!(saw_damage, "victim should enter Damage state");
        assert!(saw_hitstop, "both fighters should experience hitstop");
        assert!((hp0 - w.fighters[1].health - 400.0).abs() < 1e-3);
        assert!((w.fighters[1].stats.recoverable_hp - 100.0).abs() < 1e-3);
        // Attacker gains 0.125 * 400 = 50 Ki; victim gains 0.25 * 400 = 100 Ki.
        assert!((w.fighters[0].ki - 50.0).abs() < 1e-3);
        assert!((w.fighters[1].ki - 100.0).abs() < 1e-3);
        // Victim was pushed backward along -Z.
        assert!(w.fighters[1].position.z < -1.1);
        // After hitstun finishes, victim returns to neutral and combo resets.
        assert!(w.fighters[1].state.id.is_idle());
        assert_eq!(w.fighters[1].stats.combo_count, 0);
        assert_eq!(w.fighters[1].stats.combo_damage, 0.0);
    }

    #[test]
    fn a_combo_ends_without_a_damage_state() {
        let mut w = BattleWorld::new_training_arena();
        w.fighters[1].stats.combo_count = 3;
        w.step(&[]);
        assert_eq!(w.fighters[1].stats.combo_count, 0);
        w.fighters[1].state.id = MobStateId::Damage;
        w.fighters[1].stats.combo_count = 3;
        w.fighters[1].damage.raise_hitstop(5.0);
        w.step(&[]);
        assert_eq!(w.fighters[1].stats.combo_count, 3);
    }

    #[test]
    fn guard_stamina_drain_leads_to_guard_break_and_recovery() {
        let bdm = build_bdm(64, |_, k, raw| {
            let dt = if k == state_index::GUARD {
                damage_type::GUARD
            } else {
                damage_type::NORMAL
            };
            // Guard hit drains 200 stamina, 50 chip damage.
            write_sub(raw, dt, 50, 200, 0.15, 0.85, 2, 2, [0.0; 3], 0.0, 0x102);
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[1].stamina = 150.0;
        w.fighters[1].ki = 0.0;
        let guard_in = PlayerInput {
            buttons: btn::GUARD,
            ..Default::default()
        };
        // Hold guard for 20 ticks so we are past the 12-frame Just Guard window.
        for _ in 0..20 {
            w.step(&[PlayerInput::default(), guard_in]);
        }
        assert_eq!(w.fighters[1].state.id, MobStateId::Guard);

        // First attack breaks guard (200 > 150 stamina).
        w.fighters[0].enter_skill(20, &Default::default());
        let mut broke = false;
        for _ in 0..30 {
            w.step(&[PlayerInput::default(), guard_in]);
            if w.fighters[1].state.id == MobStateId::GuardBreak {
                broke = true;
            }
        }
        assert!(
            broke,
            "depleting stamina while guarding must trigger GuardBreak"
        );
        assert!(w.fighters[1].stats.is_stamina_broken());

        // While stamina-broken, fighter cannot re-enter Guard even holding GUARD.
        for _ in 0..60 {
            w.step(&[PlayerInput::default(), guard_in]);
            assert_ne!(w.fighters[1].state.id, MobStateId::Guard);
        }

        // Wait until stamina break finishes: stamina refills to max_stamina.
        for _ in 0..600 {
            w.step(&[PlayerInput::default(); 2]);
        }
        assert!(!w.fighters[1].stats.is_stamina_broken());
        assert!((w.fighters[1].stamina - w.fighters[1].max_stamina).abs() < 1e-3);
    }

    #[test]
    fn just_guard_rewards_defender_and_penalizes_attacker() {
        let bdm = build_bdm(64, |_, k, raw| {
            let dt = if k == state_index::GUARD {
                damage_type::GUARD
            } else {
                damage_type::NORMAL
            };
            write_sub(raw, dt, 500, 100, 0.2, 0.8, 3, 3, [0.0; 3], 0.0, 0x82);
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].stamina = 100.0;
        w.fighters[1].ki = 0.0;
        let hp_before = w.fighters[1].health;
        let guard_in = PlayerInput {
            buttons: btn::GUARD,
            ..Default::default()
        };

        // Start attacker swing; defender presses guard right before hitbox connects (frame 5).
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_jg = false;
        let mut attacker_broke = false;
        for tick in 0..25 {
            let def_in = if tick >= 2 {
                guard_in
            } else {
                PlayerInput::default()
            };
            w.step(&[PlayerInput::default(), def_in]);
            if w.resolved_hits.iter().any(|r| r.just_guarded) {
                saw_jg = true;
            }
            if w.fighters[0].state.id == MobStateId::GuardBreak {
                attacker_broke = true;
            }
        }
        assert!(
            saw_jg,
            "blocking within 12 frames of guard start must Just Guard"
        );
        assert_eq!(
            w.fighters[1].health, hp_before,
            "Just Guard takes zero damage"
        );
        assert!(w.fighters[1].ki >= JUST_GUARD_KI_BONUS - 1e-3);
        assert!(
            attacker_broke,
            "Just Guard draining attacker's last 100 stamina should guard-break attacker"
        );
    }

    #[test]
    fn a_button_held_since_before_the_guard_does_not_just_guard() {
        let mut w = just_guard_world();
        let start = w.fighters[1].mob_action.bac().share_base + 0x36;
        for _ in 0..JUST_GUARD_WINDOW_FRAMES as u32 + 2 {
            w.fighters[1].change_state(MobStateId::Damage);
            w.step(&[PlayerInput::default(), held(btn::GUARD)]);
        }
        w.fighters[1].change_state(MobStateId::Fw);
        w.fighters[1].change_state(MobStateId::Guard);
        assert_eq!(w.fighters[1].mob_action.action_id(), start);
        w.step(&[PlayerInput::default(), held(btn::GUARD)]);
        assert!(w.fighters[1].damage.guard_time > JUST_GUARD_WINDOW_FRAMES);
        w.step(&[PlayerInput::default(); 2]);
        w.step(&[PlayerInput::default(); 2]);
        assert_eq!(w.fighters[1].damage.guard_time, 0.0);
    }

    /// A fight in which the second fighter just guards what the first does.
    fn just_guard_world() -> BattleWorld {
        let bdm = build_bdm(64, |_, k, raw| {
            let dt = if k == state_index::GUARD {
                damage_type::GUARD
            } else {
                damage_type::NORMAL
            };
            write_sub(raw, dt, 500, 100, 0.2, 0.8, 3, 3, [0.0; 3], 0.0, 0x82);
        });
        combat_world(bdm, |_| {})
    }

    /// Attacks and has it just guarded, up to the tick of the hit.
    fn attack_into_just_guard(w: &mut BattleWorld) {
        w.fighters[0].enter_skill(20, &Default::default());
        for tick in 0..25 {
            let guard = if tick >= 2 { btn::GUARD } else { 0 };
            w.step(&[PlayerInput::default(), held(guard)]);
            if w.resolved_hits.iter().any(|r| r.just_guarded) {
                return;
            }
        }
        panic!("nothing was just guarded");
    }

    fn held(buttons: u32) -> PlayerInput {
        PlayerInput {
            buttons,
            ..Default::default()
        }
    }

    #[test]
    fn a_just_guard_ends_the_attack_until_the_next_action() {
        let mut w = just_guard_world();
        attack_into_just_guard(&mut w);
        let action = w.fighters[0].mob_action.starts();
        let mut ticks = 0;
        // Also past the slow motion, which ends sooner.
        while w.fighters[0].mob_action.starts() == action {
            assert!(w.fighters[0].damage.cancel_locked, "tick {ticks}");
            let light = if ticks % 2 == 0 { btn::LIGHT } else { 0 };
            w.step(&[held(light), PlayerInput::default()]);
            assert!(w.hits.is_empty(), "the attack no longer hits");
            ticks += 1;
            assert!(ticks < 300);
        }
        assert!(ticks > JUST_GUARD_ATTACKER_SLOW_FRAMES as u32);
        assert_ne!(w.fighters[0].mob_action.action_id(), 20);
        assert!(!w.fighters[0].damage.cancel_locked);
    }

    #[test]
    fn a_just_guarded_shot_costs_its_owner_nothing() {
        let mut w = just_guard_world();
        attack_into_just_guard(&mut w);
        let blow = w.hits[0].clone();
        let shot = |is_shot: bool| {
            let mut w = just_guard_world();
            w.fighters[0].enter_skill(20, &Default::default());
            let hit = HitResult {
                shot: is_shot.then(|| crate::hit::ShotHit {
                    id: 1,
                    bank: Arc::new(crate::shot::ShotBank {
                        category: 0,
                        number: 0,
                        skill_id: 0,
                        bsa: Default::default(),
                        bdm: None,
                    }),
                    attack: 100.0,
                    power: 0,
                }),
                ..blow.clone()
            };
            let stamina = w.fighters[0].stamina;
            let result = w.apply_just_guard(&hit, 0);
            assert!(result.just_guarded);
            assert_eq!(w.fighters[1].state.id, MobStateId::JustGuard);
            let a = &w.fighters[0];
            let is_slowed = a.mob_action.has_rate_override();
            (stamina - a.stamina, a.damage.cancel_locked, is_slowed)
        };
        assert_eq!(shot(true), (0.0, false, false));
        assert_eq!(shot(false), (JUST_GUARD_ATTACKER_STAMINA_LOSS, true, true));
    }

    #[test]
    fn blowdown_launch_bound_down_wakeup_and_ukemi() {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::BLOW_DOWN,
                300,
                0,
                0.0,
                0.0,
                2,
                2,
                [0.0, 0.25, 0.3],
                -0.02,
                0x82,
            );
        });

        // Path A: no ukemi -> BlowDown -> Bound -> Down -> Wakeup -> Fw.
        let mut w = combat_world(bdm.clone(), |_| {});
        w.fighters[0].enter_skill(20, &Default::default());
        let mut visited = Vec::new();
        for _ in 0..160 {
            w.step(&[PlayerInput::default(); 2]);
            let st = w.fighters[1].state.id;
            if visited.last() != Some(&st) {
                visited.push(st);
            }
        }
        assert!(
            visited.contains(&MobStateId::BlowDown),
            "states: {visited:?}"
        );
        assert!(visited.contains(&MobStateId::Bound), "states: {visited:?}");
        assert!(visited.contains(&MobStateId::Down), "states: {visited:?}");
        assert!(visited.contains(&MobStateId::Wakeup), "states: {visited:?}");
        assert!(w.fighters[1].state.id.is_idle());

        // Path B: press ukemi (LIGHT) during BlowDown -> DownRecovery -> Fw.
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_recovery = false;
        for tick in 0..80 {
            let def_in = if tick == 15 {
                PlayerInput {
                    buttons: btn::LIGHT,
                    ..Default::default()
                }
            } else {
                PlayerInput::default()
            };
            w.step(&[PlayerInput::default(), def_in]);
            if w.fighters[1].state.id == MobStateId::DownRecovery {
                saw_recovery = true;
            }
        }
        assert!(
            saw_recovery,
            "pressing action during BlowDown should ukemi into DownRecovery"
        );
        assert!(w.fighters[1].state.id.is_idle());
    }

    #[test]
    fn blowdown_into_wall_triggers_wall_down() {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::BLOW_DOWN,
                200,
                0,
                0.0,
                0.0,
                0,
                0,
                [0.0, 0.12, 0.9],
                -0.01,
                0x82,
            );
        });
        let mut w = combat_world(bdm, |_| {});
        w.apply_stage(Terrain::Mesh(demo_stage()), 40.0, 30.0, |_| None);
        // Place victim near the -Z wall at z = -20.
        w.fighters[0].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -17.0);
        w.fighters[1].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -18.1);
        w.fighters[0].facing = Vec3::NEG_Z;
        w.fighters[1].facing = Vec3::Z;
        w.fighters[0].airborne = true;
        w.fighters[1].airborne = true;

        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_wall = false;
        for _ in 0..80 {
            w.step(&[PlayerInput::default(); 2]);
            if w.fighters[1].state.id == MobStateId::WallDown {
                saw_wall = true;
            }
        }
        assert!(
            saw_wall,
            "BlowDown colliding with stage wall must trigger WallDown"
        );
    }

    /// The later heavy attacks of Goku's string freeze both fighters for 30 frames
    /// and hold the victim up for 32. If the freeze used up that time, the victim
    /// would fall below the next attack.
    #[test]
    fn launched_victim_hangs_after_the_hitstop() {
        const STOP: i16 = 30;
        const HANG: u16 = 32;
        let bdm = build_bdm(64, |_, _, raw| {
            let launch = [0.0, 0.0, 0.05];
            let kind = damage_type::BLOW_DOWN;
            write_sub(raw, kind, 15, 0, 0.0, 0.0, STOP, STOP, launch, 0.0, 0x82);
            raw[0x4E..0x50].copy_from_slice(&HANG.to_le_bytes());
        });
        let mut w = combat_world(bdm, |_| {});
        for f in &mut w.fighters {
            f.airborne = true;
            f.position.y += 5.0;
        }
        w.fighters[0].enter_skill(20, &Default::default());
        let mut height = 0.0;
        let (mut frozen, mut hung) = (0, 0);
        for _ in 0..120 {
            w.step(&[PlayerInput::default(); 2]);
            let victim = &w.fighters[1];
            if victim.state.id != MobStateId::BlowDown {
                height = victim.position.y;
            } else if victim.damage.in_hitstop {
                frozen += 1;
            } else if victim.position.y > height - 1e-3 {
                hung += 1;
            }
        }
        // The tick in which its new action begins does not count.
        assert_eq!(frozen, STOP as i32 + 1);
        assert!((HANG as i32..HANG as i32 + 3).contains(&hung), "{hung}");
    }

    /// A fully charged heavy freezes its victim for a moment, then lets it fly off in slow
    /// motion.
    #[test]
    fn launched_victim_flies_off_in_slow_motion() {
        const SLOW: u16 = 20;
        /// Frames the victim's action has played and how far it was thrown, `ticks` after the hit.
        fn after(slow: u16, ticks: u32) -> (f32, f32) {
            let bdm = build_bdm(64, |_, _, raw| {
                let launch = [0.0, 0.0, 0.2];
                let kind = damage_type::BLOW_DOWN;
                write_sub(raw, kind, 15, 0, 0.0, 0.0, 4, 4, launch, 0.0, 0x82);
                raw[0x76..0x78].copy_from_slice(&slow.to_le_bytes());
                raw[0x7C..0x80].copy_from_slice(&0.25f32.to_le_bytes());
            });
            let mut w = combat_world(bdm, |_| {});
            for f in &mut w.fighters {
                f.airborne = true;
                f.position.y += 5.0;
            }
            w.fighters[0].enter_skill(20, &Default::default());
            let start = w.fighters[1].position;
            let mut since = 0;
            for _ in 0..200 {
                if since == ticks {
                    break;
                }
                w.step(&[PlayerInput::default(); 2]);
                let victim = &w.fighters[1];
                if victim.state.id == MobStateId::BlowDown && !victim.damage.in_hitstop {
                    since += 1;
                }
            }
            assert_eq!(since, ticks, "still flying");
            let victim = &w.fighters[1];
            let moved = victim.position - start;
            (
                victim.mob_action.raw_frame() as f32 / 65536.0,
                math::hypot(moved.x, moved.z),
            )
        }
        let (frames, way) = after(0, 12);
        let (slow_frames, slow_way) = after(SLOW, 12);
        assert!(slow_frames < frames * 0.4, "{slow_frames} of {frames}");
        assert!(slow_way < way * 0.4, "{slow_way} of {way}");
        // It ends on time.
        let (a, b) = (after(SLOW, 24).0, after(SLOW, 34).0);
        assert!((b - a - 10.0).abs() < 0.01, "{a} to {b}");
    }

    #[test]
    fn bdm_l7_float_height_and_h5_ground_bounce_use_correct_timers() {
        // Case A: Goku L7 (`GOK_PLAYER.bdm[0]`): FLOAT_BACK, launch=[0, 0.075, 0.015],
        // ay=0, +0x4E (knockback_delay)=8, +0x34 (recovery_lock)=42, +0x3A (steer)=100.
        let bdm_l7 = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::FLOAT_BACK,
                100,
                0,
                0.0,
                0.0,
                0,
                0,
                [0.0, 0.075, 0.015],
                0.0,
                0x82,
            );
            raw[0x34..0x36].copy_from_slice(&42u16.to_le_bytes());
            raw[0x3A..0x3C].copy_from_slice(&100u16.to_le_bytes());
            raw[0x4E..0x50].copy_from_slice(&8u16.to_le_bytes());
        });
        let mut w = combat_world(bdm_l7, |_| {});
        let start_y = w.fighters[1].position.y;
        w.fighters[0].enter_skill(20, &Default::default());
        let mut peak_rise = 0.0f32;
        let mut saw_float = false;
        let mut saw_recovery_lock = 0.0f32;
        for _ in 0..50 {
            w.step(&[PlayerInput::default(); 2]);
            if w.fighters[1].state.id == MobStateId::FloatDown {
                if !saw_float {
                    saw_recovery_lock = w.fighters[1].damage.recovery_lock;
                }
                saw_float = true;
            }
            peak_rise = peak_rise.max(w.fighters[1].position.y - start_y);
        }
        assert!(saw_float);
        assert!(
            (saw_recovery_lock - 42.0).abs() <= 1.0,
            "recovery_lock should come from +0x34 (~42), got {saw_recovery_lock}"
        );
        assert!(
            peak_rise < 1.3,
            "L7 float peak should stay low enough to combo (<1.3m), got {peak_rise:.3}m"
        );

        // Case B: Goku H5 (`CMN.bdm[110]`): BLOW_DOWN, launch=[0, -1.3, 0.2],
        // ay=0, +0x38 (ground_bounce_lock)=0, +0x3A (steer)=100.
        let bdm_h5 = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::BLOW_DOWN,
                250,
                0,
                0.0,
                0.0,
                0,
                0,
                [0.0, -1.3, 0.2],
                0.0,
                0x82,
            );
            raw[0x38..0x3A].copy_from_slice(&0u16.to_le_bytes());
            raw[0x3A..0x3C].copy_from_slice(&100u16.to_le_bytes());
            raw[0x4E..0x50].copy_from_slice(&15u16.to_le_bytes());
        });
        let mut w = combat_world(bdm_h5, |_| {});
        let start_z = w.fighters[1].position.z;
        w.fighters[0].enter_skill(20, &Default::default());
        let mut hit_tick = None;
        let mut bound_tick = None;
        for tick in 0..40 {
            w.step(&[PlayerInput::default(); 2]);
            if hit_tick.is_none() && !w.resolved_hits.is_empty() {
                hit_tick = Some(tick);
            }
            if bound_tick.is_none() && w.fighters[1].state.id == MobStateId::Bound {
                bound_tick = Some(tick);
            }
        }
        let hit_tick = hit_tick.expect("H5 should land");
        let bound_tick = bound_tick.expect("H5 should bounce into Bound instead of sliding");
        assert!(
            bound_tick - hit_tick <= 5,
            "H5 should bounce immediately (within 5 frames), took {} frames",
            bound_tick - hit_tick
        );
        assert!(
            (w.fighters[1].position.z - start_z).abs() < 4.0,
            "H5 should not slide far across the ground"
        );
    }

    #[test]
    fn invisible_wall_does_not_splat_and_calc_throw_steers_away_from_walls() {
        use crate::stage_mesh::StageMesh;

        // Build a stage with a splattable floor and an INVISIBLE wall at z = -5.
        let floor_tris = [
            (
                [
                    Vec3::new(-40.0, 0.0, -40.0),
                    Vec3::new(40.0, 0.0, -40.0),
                    Vec3::new(40.0, 0.0, 40.0),
                ],
                true,
            ),
            (
                [
                    Vec3::new(-40.0, 0.0, -40.0),
                    Vec3::new(40.0, 0.0, 40.0),
                    Vec3::new(-40.0, 0.0, 40.0),
                ],
                true,
            ),
        ];
        let invis_wall_tris = [
            (
                [
                    Vec3::new(-40.0, 0.0, -5.0),
                    Vec3::new(40.0, 0.0, -5.0),
                    Vec3::new(40.0, 30.0, -5.0),
                ],
                false,
            ),
            (
                [
                    Vec3::new(-40.0, 0.0, -5.0),
                    Vec3::new(40.0, 30.0, -5.0),
                    Vec3::new(-40.0, 30.0, -5.0),
                ],
                false,
            ),
        ];
        let mesh = StageMesh::new_with_splat(floor_tris.into_iter().chain(invis_wall_tris))
            .expect("stage mesh");
        let terrain = Terrain::Mesh(mesh);

        // Part 1: BlowDown directly into the invisible wall (`THROW_IGNORE_WALLS`)
        // must be stopped by the boundary without entering `WallDown`.
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::BLOW_DOWN,
                200,
                0,
                0.0,
                0.0,
                0,
                0,
                [0.0, 0.12, 0.9],
                -0.01,
                0x82 | hit_flags::THROW_IGNORE_WALLS,
            );
        });
        let mut w = combat_world(bdm, |_| {});
        w.apply_stage(terrain.clone(), 40.0, 30.0, |_| None);
        w.fighters[0].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -2.0);
        w.fighters[1].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -3.1);
        w.fighters[0].facing = Vec3::NEG_Z;
        w.fighters[1].facing = Vec3::Z;
        w.fighters[0].airborne = true;
        w.fighters[1].airborne = true;

        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_blow = false;
        for _ in 0..80 {
            w.step(&[PlayerInput::default(); 2]);
            if w.fighters[1].state.id == MobStateId::BlowDown {
                saw_blow = true;
            }
            assert_ne!(
                w.fighters[1].state.id,
                MobStateId::WallDown,
                "invisible walls must never trigger WallDown"
            );
            assert!(
                w.fighters[1].position.z >= -5.0,
                "invisible wall must still contain fighter"
            );
        }
        assert!(saw_blow);

        // Part 2: `CalcThrow` without `THROW_IGNORE_WALLS` sweeps `THROW_ANGLES`
        // and steers knockback away from the wall into open space.
        let mut victim = w.fighters[1].clone();
        victim.position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -3.0);
        victim.damage.hit_dir = Vec3::NEG_Z;
        victim.damage.last_bdm_launch = Vec3::new(0.0, 0.0, 0.8);
        victim.damage.last_bdm_flags = 0;
        victim.damage.last_bdm_flight_frames = 20.0;
        let (vel, _) = calc_throw_velocity(&victim, None, None, Some(&terrain));
        assert!(
            vel.x.abs() > 0.5 && vel.z >= -0.05,
            "CalcThrow must steer away from the z=-5 wall, got {vel}"
        );
    }

    #[test]
    fn heavy_stamina_break_leads_to_stun_after_wakeup() {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::HEAVY_STAMINA_BREAK,
                300,
                0,
                0.0,
                0.0,
                2,
                2,
                [0.0, 0.2, 0.25],
                -0.02,
                0x82,
            );
            raw[0x54..0x58].copy_from_slice(&0x1_0000u32.to_le_bytes());
            raw[0x5C..0x60].copy_from_slice(&30f32.to_le_bytes());
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_stun = false;
        for _ in 0..250 {
            w.step(&[PlayerInput::default(); 2]);
            if w.fighters[1].state.id == MobStateId::Stun {
                saw_stun = true;
            }
        }
        assert!(
            saw_stun,
            "Heavy stamina break wakeup must transition into Stun"
        );
        assert!(w.fighters[1].stats.is_stamina_broken());
    }

    #[test]
    fn super_armor_and_bac_invulnerability_work() {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::NORMAL,
                300,
                150,
                0.2,
                0.8,
                0,
                0,
                [0.0; 3],
                0.0,
                0x82,
            );
        });

        // Full invulnerability (BAC type 0x03 invuln_type = 0): ignores hit completely.
        let mut w = combat_world(bdm.clone(), |bac| {
            bac.entries[10]
                .types
                .push(BacTypeItems::Invulnerability(vec![BacInvulnerability {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 30,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    invuln_type: invuln_type::FULL,
                    invuln_flags: 0,
                }]));
        });
        let hp0 = w.fighters[1].health;
        w.fighters[1].enter_skill(10, &Default::default());
        w.fighters[0].enter_skill(20, &Default::default());
        for _ in 0..20 {
            w.step(&[PlayerInput::default(); 2]);
        }
        assert_eq!(
            w.fighters[1].health, hp0,
            "full invulnerability must block damage"
        );
        assert_ne!(w.fighters[1].state.id, MobStateId::Damage);

        // Super armor (invuln_type = 2): takes damage, stays in Skill without hitstun.
        let mut w = combat_world(bdm, |bac| {
            bac.entries[10]
                .types
                .push(BacTypeItems::Invulnerability(vec![BacInvulnerability {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 30,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    invuln_type: invuln_type::SUPER_ARMOR,
                    invuln_flags: 0,
                }]));
        });
        let hp0 = w.fighters[1].health;
        w.fighters[1].enter_skill(10, &Default::default());
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_armor = false;
        for _ in 0..20 {
            w.step(&[PlayerInput::default(); 2]);
            if w.resolved_hits.iter().any(|r| r.super_armored) {
                saw_armor = true;
            }
            assert_ne!(w.fighters[1].state.id, MobStateId::Damage);
        }
        assert!(saw_armor);
        assert!((hp0 - w.fighters[1].health - 300.0).abs() < 1e-3);
    }

    fn with_armor(kind: i16) -> Fighter {
        let mut w = combat_world(build_bdm(1, |_, _, _| {}), |bac| {
            bac.entries[10]
                .types
                .push(BacTypeItems::Invulnerability(vec![BacInvulnerability {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 30,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    invuln_type: kind,
                    invuln_flags: 0,
                }]));
        });
        w.fighters[1].enter_skill(10, &Default::default());
        w.fighters.swap_remove(1)
    }

    fn armored(victim: &Fighter, code: u16, flags: u32) -> TakenHit {
        let mut hit = TakenHit {
            code,
            damage: 300.0,
            recover_rate: 0.5,
            armored: false,
            clears_recoverable: true,
            without_stop: false,
        };
        apply_armor(victim, flags, false, &mut hit);
        hit
    }

    /// A counter: fighter 1 plays action 10 with this armour, which a
    /// command with these conditions follows (action 11), and is hit.
    fn counter(kind: i16, conditions: u32, code: u16, flags: u32) -> (BattleWorld, ResolvedHit) {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(raw, code, 500, 0, 0.0, 0.0, 9, 8, [0.0; 3], 0.0, flags);
        });
        let hdr = BacItemHeader {
            start_time: 0,
            duration: 30,
            unk04: 0,
            cond_flags: 0,
        };
        let mut w = combat_world(bdm, |bac| {
            for t in &mut bac.entries[10].types {
                if let BacTypeItems::BcmCallback(windows) = t {
                    windows[0].cancel_flags |= 0x10;
                }
            }
            bac.entries[10]
                .types
                .push(BacTypeItems::Invulnerability(vec![BacInvulnerability {
                    hdr,
                    invuln_type: kind,
                    invuln_flags: 0,
                }]));
        });
        let mut tree = build_bcm(&[
            BcmSpec {
                child: Some(1),
                ..Default::default()
            },
            BcmSpec {
                buttons: btn::LIGHT,
                receiver: 1,
                bac: 10,
                child: Some(2),
                ..Default::default()
            },
            BcmSpec {
                receiver: 1,
                bac: 11,
                ..Default::default()
            },
        ]);
        tree.entries[2].cancel_flags = conditions;
        w.fighters[1].set_bcm(Arc::new(BcmSet::with_base(tree)));
        w.fighters[0].enter_skill(20, &Default::default());
        let light = PlayerInput {
            buttons: btn::LIGHT,
            ..Default::default()
        };
        w.step(&[PlayerInput::default(), light]);
        let before = w.fighters[1].health;
        while w.resolved_hits.is_empty() {
            assert!(w.tick < 40, "no hit");
            w.fighters[0].damage.raise_slow(5.0, 1.0);
            w.step(&[PlayerInput::default(); 2]);
        }
        let hit = w.resolved_hits[0].clone();
        assert_eq!(w.fighters[1].health == before, hit.super_armored);
        (w, hit)
    }

    const ANY: u32 = 0x1000;
    const BLOW: u32 = 0x10000;
    const SHOT: u32 = 0x20000;

    #[test]
    fn a_counter_answers_the_hit_that_it_catches() {
        let answers = |kind, conditions, flags| {
            let (mut w, hit) = counter(kind, conditions, damage_type::NORMAL, flags);
            for _ in 0..34 {
                w.step(&[PlayerInput::default(); 2]);
                if w.fighters[1].mob_action.action_id() == 11 {
                    assert!(!w.fighters[1].damage.blow_caught);
                    return (hit.super_armored, true);
                }
            }
            (hit.super_armored, false)
        };
        for kind in [6, 7] {
            assert_eq!(answers(kind, BLOW, 0), (true, true), "{kind}");
            // One for shots does not stop blows.
            assert_eq!(answers(kind, SHOT, 0), (false, false), "{kind}");
            // Some hits cannot be answered.
            let flags = hit_flags::NO_COUNTER;
            assert_eq!(answers(kind, BLOW, flags), (true, false), "{kind}");
        }
        assert_eq!(answers(3, BLOW, 0), (true, true));
        // The cancel window of the action is open for an answer to any hit.
        assert_eq!(answers(6, ANY, 0), (true, true));
        assert_eq!(answers(6, ANY, hit_flags::NO_COUNTER), (true, false));
    }

    #[test]
    fn only_one_kind_of_counter_goes_without_hitstop() {
        let (w, _) = counter(6, BLOW, damage_type::NORMAL, 0);
        assert_eq!(w.fighters[0].damage.hitstop_frames, 9.0);
        assert_eq!(w.fighters[1].damage.hitstop_frames, 8.0);
        let (w, _) = counter(7, BLOW, damage_type::NORMAL, 0);
        assert_eq!(w.fighters[0].damage.hitstop_frames, 0.0);
        assert_eq!(w.fighters[0].damage.slow_frames, 0.0);
        assert_eq!(w.fighters[1].damage.hitstop_frames, 0.0);
    }

    #[test]
    fn each_armor_takes_its_own_part_of_a_hit() {
        // Kind 2 keeps standing but loses health, 3 loses nothing.
        let hit = armored(&with_armor(2), damage_type::NORMAL, 0);
        assert_eq!((hit.code, hit.damage, hit.armored), (0, 300.0, true));
        assert!(!hit.clears_recoverable);
        let hit = armored(&with_armor(3), damage_type::GUARD_BREAK, 0);
        assert_eq!((hit.code, hit.damage, hit.armored), (0, 0.0, true));

        // Kind 5 gives way to a guard break and once the stamina is broken.
        let mut stamina = with_armor(5);
        assert!(armored(&stamina, damage_type::NORMAL, 0).armored);
        assert!(!armored(&stamina, damage_type::GUARD_BREAK, 0).armored);
        stamina.stats.stamina_break_frames = 10.0;
        assert!(!armored(&stamina, damage_type::NORMAL, 0).armored);

        // Some hits go through 2 and 5 but not 3, others through every armour.
        let breaks = hit_flags::BREAKS_ARMOR;
        assert!(!armored(&with_armor(2), damage_type::NORMAL, breaks).armored);
        assert!(armored(&with_armor(3), damage_type::NORMAL, breaks).armored);
        assert!(!armored(&with_armor(3), damage_type::LARGE_SHOT, 0).armored);
    }

    #[test]
    fn throws_bend_all_the_way_with_full_weight() {
        let mut victim = with_armor(0);
        victim.damage.hit_dir = Vec3::Z;
        victim.damage.last_bdm_launch = Vec3::new(0.0, 0.0, 0.8);
        victim.damage.last_bdm_flags = hit_flags::THROW_STEERED;
        victim.damage.last_bdm_steer_weight = 1.0;
        let aim = Vec3::new(1.0, 0.0, 0.0);
        let (vel, _) = calc_throw_velocity(&victim, Some(aim), None, None);
        assert!((vel - aim * 0.8).length() < 1e-5, "{vel}");
        // Not when the attacker looks more than 100 degrees away.
        let (vel, _) = calc_throw_velocity(&victim, Some(Vec3::NEG_Z), None, None);
        assert!((vel - Vec3::Z * 0.8).length() < 1e-5, "{vel}");
    }

    #[test]
    fn lethal_hit_kos_fighter_into_dead_state() {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::NORMAL,
                1000,
                0,
                0.1,
                0.8,
                0,
                0,
                [0.0; 3],
                0.0,
                0x82,
            );
        });
        let mut w = combat_world(bdm, |_| {});
        w.fighters[1].health = 500.0;
        w.fighters[0].enter_skill(20, &Default::default());
        for _ in 0..80 {
            w.step(&[PlayerInput::default(); 2]);
        }
        assert!(w.fighters[1].stats.ko);
        assert_eq!(w.fighters[1].health, 0.0);
        assert_eq!(w.fighters[1].state.id, MobStateId::Dead);
        assert!(w.fighters[1].is_invincible());
    }

    #[test]
    fn bcm_hit_cancel_and_evasive_out_of_damage_work() {
        // Entry 1: LIGHT -> BAC 20 (neutral), child Entry 2: HEAVY -> BAC 10 (only on hit, `0x8`),
        // sibling Entry 3: JUMP -> BAC 12 (Z-Vanish: only from damage state `0x10`, costs 200 stamina).
        let bcm = {
            let mut f = build_bcm(&[
                BcmSpec {
                    child: Some(1),
                    ..Default::default()
                },
                BcmSpec {
                    buttons: btn::LIGHT,
                    receiver: 1,
                    bac: 20,
                    sibling: Some(3),
                    child: Some(2),
                    ..Default::default()
                },
                BcmSpec {
                    buttons: btn::HEAVY,
                    receiver: 1,
                    bac: 10,
                    ..Default::default()
                },
                BcmSpec {
                    buttons: btn::JUMP,
                    receiver: 5,
                    bac: 12,
                    ..Default::default()
                },
            ]);
            // Entry 2 requires attack hit (`0x8`).
            f.entries[2].cancel_flags = 0x8;
            // Entry 3 requires damage state (`0x10`) and costs 200 stamina.
            f.entries[3].bac_entry_id_1c = 0x10;
            f.entries[3].stamina_cost = 200;
            Arc::new(BcmSet::with_base(f))
        };

        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::NORMAL,
                200,
                0,
                0.05,
                0.8,
                0,
                0,
                [0.0; 3],
                0.0,
                0x82,
            );
        });
        let mut w = combat_world(bdm, |_| {});
        for f in &mut w.fighters {
            f.set_bcm(Arc::clone(&bcm));
        }

        // Attacker presses LIGHT -> lands hit -> cancels into HEAVY (BAC 10);
        // Victim takes Damage -> presses EVASIVE -> spends 200 stamina to enter BAC 12!
        let light = PlayerInput {
            buttons: btn::LIGHT,
            ..Default::default()
        };
        let heavy = PlayerInput {
            buttons: btn::HEAVY,
            ..Default::default()
        };
        // `Command::can_execute_bcm_entry` maps `btn::JUMP` to `btn::ASCEND` in the ring.
        let evasive = PlayerInput {
            buttons: btn::ASCEND,
            ..Default::default()
        };
        let mut attacker_canceled_on_hit = false;
        let mut victim_evaded = false;
        let stam_before = w.fighters[1].stamina;
        for tick in 0..30 {
            let p0 = match tick {
                0 => light,
                14 => heavy,
                _ => PlayerInput::default(),
            };
            let p1 = if tick >= 16 && w.fighters[1].state.id == MobStateId::Damage && !victim_evaded
            {
                evasive
            } else {
                PlayerInput::default()
            };
            w.step(&[p0, p1]);
            if w.fighters[0].mob_action.action_id() == 10 {
                attacker_canceled_on_hit = true;
            }
            if w.fighters[1].state.id == MobStateId::Skill
                && w.fighters[1].mob_action.action_id() == 12
            {
                victim_evaded = true;
            }
        }
        assert!(
            attacker_canceled_on_hit,
            "hit-confirm cancel (0x8) must trigger on hit"
        );
        assert!(
            victim_evaded,
            "evasive (0x10) must trigger out of Damage state"
        );
        assert!(
            w.fighters[1].stamina <= stam_before - 190.0,
            "evasive must deduct stamina cost"
        );
    }

    #[test]
    fn spindown_plays_tailspin_stays_level_no_wall_splat_and_bounds_with_0x50() {
        let bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::SPIN_DOWN,
                250,
                0,
                0.0,
                0.0,
                2,
                2,
                [0.0, 0.22, 0.25],
                -0.02,
                0x90,
            );
        });

        // Path A: SpinDown plays CMN.bac[0xaa], keeps pitch level, lands in Bound[0x50].
        let mut w = combat_world(bdm.clone(), |_| {});
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_spin_down = false;
        let mut spin_action = -1;
        let mut max_spin_pitch = 0.0f32;
        let mut bound_action = -1;
        for _ in 0..160 {
            w.step(&[PlayerInput::default(); 2]);
            let v = &w.fighters[1];
            if v.state.id == MobStateId::SpinDown {
                saw_spin_down = true;
                spin_action = v.mob_action.action_id() - v.mob_action.bac().share_base;
                max_spin_pitch = max_spin_pitch.max(v.pitch.abs());
            } else if v.state.id == MobStateId::Bound && bound_action < 0 {
                bound_action = v.mob_action.action_id() - v.mob_action.bac().share_base;
            }
        }
        assert!(saw_spin_down, "SPIN_DOWN must enter MobStateId::SpinDown");
        assert_eq!(spin_action, 0xaa, "SpinDown must play CMN.bac[0xaa]");
        assert!(
            max_spin_pitch < 1e-4,
            "SpinDown must keep pitch level (got {max_spin_pitch})"
        );
        assert_eq!(
            bound_action, 0x50,
            "landing from SpinDown must play Bound CMN.bac[0x50]"
        );

        // Path B: SpinDown colliding with a splattable wall must NOT enter WallDown.
        let wall_bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::SPIN_DOWN,
                200,
                0,
                0.0,
                0.0,
                0,
                0,
                [0.0, 0.12, 0.9],
                -0.01,
                0x82,
            );
        });
        let mut w = combat_world(wall_bdm, |_| {});
        w.apply_stage(Terrain::Mesh(demo_stage()), 40.0, 30.0, |_| None);
        w.fighters[0].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -17.0);
        w.fighters[1].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 2.0, -18.1);
        w.fighters[0].facing = Vec3::NEG_Z;
        w.fighters[1].facing = Vec3::Z;
        w.fighters[0].airborne = true;
        w.fighters[1].airborne = true;
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_spin = false;
        let mut saw_wall = false;
        for _ in 0..80 {
            w.step(&[PlayerInput::default(); 2]);
            if w.fighters[1].state.id == MobStateId::SpinDown {
                saw_spin = true;
            }
            if w.fighters[1].state.id == MobStateId::WallDown {
                saw_wall = true;
            }
        }
        assert!(saw_spin, "victim must enter SpinDown");
        assert!(
            !saw_wall,
            "SpinDown must not transition into WallDown on wall contact"
        );

        // Path C: Ukemi out of SpinDown -> DownRecovery -> Fw.
        let mut w = combat_world(bdm, |_| {});
        w.fighters[0].enter_skill(20, &Default::default());
        let mut saw_recovery = false;
        for tick in 0..80 {
            let def_in = if tick == 15 {
                PlayerInput {
                    buttons: btn::LIGHT,
                    ..Default::default()
                }
            } else {
                PlayerInput::default()
            };
            w.step(&[PlayerInput::default(), def_in]);
            if w.fighters[1].state.id == MobStateId::DownRecovery {
                saw_recovery = true;
            }
        }
        assert!(
            saw_recovery,
            "pressing action during SpinDown should ukemi into DownRecovery"
        );
        assert!(w.fighters[1].state.id.is_idle());
    }

    #[test]
    fn sync_test_passes_with_live_damage_reactions() {
        let bdm = build_bdm(64, |id, k, raw| {
            let dt = if k == state_index::GUARD {
                damage_type::GUARD
            } else if id % 4 == 0 {
                damage_type::BLOW_DOWN
            } else if id % 4 == 1 {
                damage_type::SPIN_DOWN
            } else if id % 4 == 2 {
                damage_type::YOROKE
            } else {
                damage_type::NORMAL
            };
            write_sub(
                raw,
                dt,
                150,
                80,
                0.2,
                0.85,
                2,
                2,
                [0.0, 0.18, 0.28],
                -0.015,
                0x82,
            );
        });
        let mut w = combat_world(bdm, |_| {});
        w.arena_radius = 2.0;
        w.ceiling = 8.0;
        let bcm = Arc::new(BcmSet::with_base(crate::scenario::demo_bcm()));
        for f in &mut w.fighters {
            f.set_bcm(Arc::clone(&bcm));
            f.set_controls(Arc::new(PadLayout::xv2_default()), FlickAssist::Original);
            f.health = 100_000.0;
            f.max_health = 100_000.0;
        }
        let mut inputs = ScriptedInputs::new(42, 2);
        let mut test = SyncTest::new(w, 8);
        for _ in 0..600 {
            if let Err(desync) = test.advance(&inputs.next_tick()) {
                panic!("{desync}");
            }
        }
        assert_eq!(test.frame(), 600);
    }

    fn lidded_stage(ceiling_y: f32) -> crate::stage_mesh::StageMesh {
        let half = 40.0;
        let floor = [
            [
                Vec3::new(-half, 0.0, -half),
                Vec3::new(-half, 0.0, half),
                Vec3::new(half, 0.0, half),
            ],
            [
                Vec3::new(-half, 0.0, -half),
                Vec3::new(half, 0.0, half),
                Vec3::new(half, 0.0, -half),
            ],
        ];
        // Downward-facing lid (`normal = -Y`).
        let lid = [
            [
                Vec3::new(-half, ceiling_y, -half),
                Vec3::new(half, ceiling_y, half),
                Vec3::new(-half, ceiling_y, half),
            ],
            [
                Vec3::new(-half, ceiling_y, -half),
                Vec3::new(half, ceiling_y, -half),
                Vec3::new(half, ceiling_y, half),
            ],
        ];
        crate::stage_mesh::StageMesh::new(floor.into_iter().chain(lid)).unwrap()
    }

    #[test]
    fn downward_spike_near_ceiling_is_not_clamped_by_ceiling_hit() {
        // Goku HLLLL finisher (`GOK_PLAYER.bdm[12]`): BlowDown (`BLOW_C`) with
        // steep downward spike (`launch = [0.0, -2.6, 0.18]`).
        let spike_bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::BLOW_C,
                200,
                0,
                0.01,
                0.05,
                4,
                4,
                [0.0, -2.6, 0.18],
                0.0,
                0x0040_0010,
            );
        });

        for use_mesh in [true, false] {
            let mut w = combat_world(spike_bdm.clone(), |_| {});
            let ceiling_y = 12.0;
            if use_mesh {
                w.apply_stage(
                    Terrain::Mesh(lidded_stage(ceiling_y)),
                    40.0,
                    ceiling_y,
                    |_| None,
                );
            } else {
                w.apply_stage(Terrain::flat(0.0), 40.0, ceiling_y, |_| None);
            }
            // Place both fighters right under the ceiling (`feet.y = 9.8`,
            // well within 2.0m of the 12.0m ceiling).
            let start_y = 10.65;
            w.fighters[0].position = Vec3::new(0.0, start_y, 0.0);
            w.fighters[1].position = Vec3::new(0.0, start_y, 1.0);
            w.fighters[0].facing = Vec3::Z;
            w.fighters[1].facing = Vec3::NEG_Z;
            w.fighters[0].airborne = true;
            w.fighters[1].airborne = true;
            w.fighters[0].enter_skill(20, &Default::default());

            let mut max_drop_per_tick = 0.0f32;
            let mut saw_bound = false;
            let mut prev_y = start_y;
            for _ in 0..45 {
                w.step(&[PlayerInput::default(); 2]);
                let v = &w.fighters[1];
                assert!(
                    !v.damage.ceiling_hit,
                    "use_mesh={use_mesh}: downward spike must not trigger ceiling_hit"
                );
                assert!(
                    !v.damage.air_ceiling_clamped,
                    "use_mesh={use_mesh}: downward spike must not ceiling-clamp move_velocity.y"
                );
                max_drop_per_tick = max_drop_per_tick.max(prev_y - v.position.y);
                prev_y = v.position.y;
                if v.state.id == MobStateId::Bound {
                    saw_bound = true;
                    break;
                }
            }
            assert!(
                max_drop_per_tick > 2.0,
                "use_mesh={use_mesh}: expected initial -2.6 downward spike, max single-tick drop was {max_drop_per_tick}"
            );
            assert!(
                saw_bound,
                "use_mesh={use_mesh}: victim should spike straight to the ground into Bound"
            );
        }
    }

    #[test]
    fn upward_launch_into_ceiling_still_clamps_rise() {
        // Goku HLLL (`GOK_PLAYER.bdm[11]`): SpinDown upward launch into lid.
        let up_bdm = build_bdm(64, |_, _, raw| {
            write_sub(
                raw,
                damage_type::SPIN_DOWN,
                150,
                0,
                0.2,
                0.7,
                2,
                2,
                [0.0, 0.19, 0.1],
                0.0,
                0x90,
            );
        });
        let mut w = combat_world(up_bdm, |_| {});
        let ceiling_y = 12.0;
        w.apply_stage(
            Terrain::Mesh(lidded_stage(ceiling_y)),
            40.0,
            ceiling_y,
            |_| None,
        );
        let start_y = 10.4;
        w.fighters[0].position = Vec3::new(0.0, start_y, 0.0);
        w.fighters[1].position = Vec3::new(0.0, start_y, 1.0);
        w.fighters[0].facing = Vec3::Z;
        w.fighters[1].facing = Vec3::NEG_Z;
        w.fighters[0].airborne = true;
        w.fighters[1].airborne = true;
        w.fighters[0].enter_skill(20, &Default::default());

        let mut clamped = false;
        for _ in 0..20 {
            w.step(&[PlayerInput::default(); 2]);
            let v = &w.fighters[1];
            if v.state.id == MobStateId::SpinDown && v.damage.air_ceiling_clamped {
                clamped = true;
                assert_eq!(
                    v.move_velocity.y, 0.0,
                    "ceiling clamp must zero upward move_velocity.y"
                );
                break;
            }
        }
        assert!(
            clamped,
            "upward SpinDown launch into a flat ceiling must trigger ceiling clamp"
        );
    }

    #[test]
    fn only_walls_above_the_head_count_as_a_ceiling() {
        use toki_formats::collision::layer;
        let lid = |y: f32, layer: u32| {
            let corners = [(-40.0, -40.0), (40.0, -40.0), (40.0, 40.0), (-40.0, 40.0)];
            let [a, b, c, d] = corners.map(|(x, z)| Vec3::new(x, y, z));
            let tris = [([a, b, c], layer), ([a, c, d], layer)];
            Terrain::Mesh(crate::stage_mesh::StageMesh::new_with_layers(tris).unwrap())
        };
        let hits = |terrain: &Terrain, velocity: Vec3| {
            let mut w = combat_world(build_bdm(0, |_, _, _| {}), |_| {});
            let f = &mut w.fighters[1];
            f.position = Vec3::Y * 10.0;
            f.airborne = true;
            f.change_state(MobStateId::SpinDown);
            f.move_velocity = velocity;
            f.constrain(f.position, terrain, 100.0, 100.0);
            f.damage.ceiling_hit
        };
        let up = Vec3::Y * 0.1;
        let head = 10.0 - FIGHTER_HALF_HEIGHT + 2.0;
        assert!(hits(&lid(head + 1.9, layer::WALL), up));
        assert!(hits(&lid(head + 1.9, layer::INVISIBLE_WALL), up));
        assert!(!hits(&lid(head + 2.1, layer::WALL), up));
        assert!(!hits(&lid(head + 1.9, layer::WALL), -up));
        for other in [
            layer::GROUND,
            layer::BG_OBJECT,
            layer::INVISIBLE_WALL_CAMERA,
        ] {
            assert!(!hits(&lid(head + 1.9, other), up));
        }
    }
}
