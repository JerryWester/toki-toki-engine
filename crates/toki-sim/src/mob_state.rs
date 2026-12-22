//! The movement half of `Mob`'s state machine: `MobStateShareBase` and the
//! `MobShareState*` states that move a fighter around (decomp
//! `src/DBXV2/Game/Battle/MobStateShareBase.cpp` and `MobShareState*.cpp`).
//!
//! Each state picks `CMN.bac` actions ([`cmn`]); the actions move the body
//! through their BAC movement items and their animations' root motion
//! ([`crate::mob_action::MobAction::root_motion`]). The states themselves
//! only add the few velocities the game sets in code (`Mob +0x1a90`, per
//! frame), choose facing, and decide the next state.
//!
//! Ported: `CheckMovementTransition`, `CheckCancelTransition`,
//! `CheckMovementOrIdle`, the `CanEnter*` checks and the states Fw (idle),
//! Run, Rise, Fall, BoostDash (with its tap-to-step), Guard and Skill (an
//! action a BCM command started).
//!
//! Stand-ins, until the code behind them is decompiled or modeled:
//! - **Jump** (`MobShareStateJump`) needs the landing tables
//!   (`MobStateSelectLandingBac`) and jump parameters, which are not
//!   decompiled. Here a jump from the ground lifts off with the rise action
//!   and, like the game, becomes a rise after 0.2 s of holding.
//! - **Rise and Fall** play `CMN` 0x15 / 0x17 and move by what those actions
//!   carry. If an action brings no vertical motion, the body moves 0.125 per
//!   frame, the speed `MobShareStateRun::UpdateVerticalMove` uses.
//! - **Facing**: the `Mob` code that turns toward the stick
//!   (`GetElapsedTime` turn blend) and toward the lock-on target is not
//!   decompiled; free movement blends toward the stick at the states' own
//!   turn-blend rates and locked states face the target at once.
//! - Not modeled: lock-on distance checks (`IsTargetWithinDistSq`), hover
//!   tilt, guard deflects, guard dash/run modes, ki-blast idle
//!   (`ShootingFw`), suite height, Limit Burst, Flash Revive, stamina drain
//!   and break, transformations, giant and replay modes.

use glam::Vec3;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::input::buttons as btn;
use crate::stage_mesh::GROUND_CONTACT;

/// `MobStateId` values the sim uses (`MobStateShareBase.h`).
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
    Skill = 0x12,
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
            MobStateId::Skill => "Skill",
        }
    }
}

/// `CMN.bac` action ids the share states play (the `CMN` slot's base id is
/// 0, so these are also action ids).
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
    pub const RISE: i32 = 0x15;
    pub const FALL: i32 = 0x17;
    /// Guard start, loop, end (ground, air).
    pub const GUARD_START: [i32; 2] = [0x36, 0x39];
    pub const GUARD_LOOP: [i32; 2] = [0x37, 0x3a];
    pub const GUARD_END: [i32; 2] = [0x38, 0x3b];
}

/// `IsStickTilted(0.6f)`: `Command::vf29` compares against the squared
/// stick length.
const RUN_TILT: f32 = 0.6;
/// `MobShareStateRun::OnUpdate`'s keep-running threshold.
const RUN_KEEP_TILT: f32 = 0.55;
/// `MobShareStateRun::SelectMoveBac`'s minimum time between action changes.
const RUN_RESELECT_SECONDS: f32 = 0.133_333_34;
/// `MobShareStateRun::UpdateVerticalMove`, per frame.
const VERTICAL_SPEED: f32 = 0.125;
/// `MobShareStateJump::OnUpdate`'s default rise hold time (`Mob +0x12cc`
/// when that is not set).
const JUMP_RISE_HOLD_SECONDS: f32 = 0.2;
/// `g_riseHoverAlt140f6e508`: `MobShareStateRise` keeps rising until the
/// body is this far off the ground (± 0.25) even if ascend is let go.
const RISE_HOVER_ALT: f32 = 1.0;

/// `Mob` vf58 (0x1400c6120, read from the exe): whether a BCM entry's
/// `+0x1c` mask lets it start from mob state `state` playing share action
/// `action`. Any matching bit is enough; 0 allows every state. Damage
/// (0x10) and the bits from 0x1000 up are not modeled and never match; the
/// Idle bit's extra pad checks for state 0 and the jump-phase tests behind
/// 0x20 / 0x40 (`sub_1400ef1f0`) are simplified to "in the jump state".
pub(crate) fn activator_state_allows(bits: u32, state: i32, action: i32) -> bool {
    if bits == 0 {
        return true;
    }
    let boost = state == MobStateId::BoostDash as i32;
    let stepping = boost && (0x0d..=0x14).contains(&action);
    if bits & 0x1 != 0
        && (matches!(state, 1 | 2 | 0x0d) || (0x1a..=0x1e).contains(&state) || stepping)
    {
        return true;
    }
    if bits & 0x2 != 0 && (state == 0x12 || (0x19..=0x1e).contains(&state)) {
        return true;
    }
    if bits & 0x4 != 0 && boost && !matches!(action, 0x08 | 0x0b | 0x1c7) {
        return true;
    }
    if bits & 0x8 != 0 && ((9..=0x0c).contains(&state) || state == 0x15) {
        return true;
    }
    if bits & 0x80 != 0 && state == 0x15 {
        return true;
    }
    if bits & 0x60 != 0 && state == MobStateId::Jump as i32 {
        return true;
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
    /// From this fighter to its lock-on target.
    pub to_target: Option<Vec3>,
}

/// `CLOSE_TO_TARGET` / `FAR_FROM_TARGET` distance: the exe's default
/// (`0x140f69108`); the character's own value (`Mob +0x1218` params) is
/// not loaded.
const CLOSE_RANGE: f32 = 4.0;

/// `Mob` vf57 (0x1400c4bf0), the condition part: every bit set in a BCM
/// entry's `+0x18` mask (XV2-Tools' `PrimaryActivatorConditions`) must
/// hold. Read from the exe for 0x1/0x2 (ground/air), 0x20/0x40/0x80000
/// (target distance), 0x80/0x100 (`Mob +0xb0 & 0x10`, set by the awoken /
/// transformation code: a fighter here is always in base form), 0x400 /
/// 0x800 (`Mob +0x58` flags, always clear here) and 0x400000 (a lock
/// target). Conditions the sim cannot evaluate yet (hits, blocks, damage
/// states, projectiles, health) fail, so their entries never fire; ki and
/// stamina bits pass. Costs are not charged.
pub(crate) fn activator_conditions_allow(bits: u32, ctx: &ActivatorContext) -> bool {
    const UNMODELED: u32 = 0x8
        | 0x10
        | 0x200
        | 0x1000
        | 0x10000
        | 0x20000
        | 0x100000
        | 0x200000
        | 0x1000000
        | 0x1000_0000
        | 0x2000_0000
        | 0x4000_0000
        | 0x8000_0000;
    if bits & UNMODELED != 0 {
        return false;
    }
    if bits & 0x1 != 0 && ctx.airborne {
        return false;
    }
    if bits & 0x2 != 0 && !ctx.airborne {
        return false;
    }
    // Base form: 0x80 holds, 0x100 does not; both together are ignored.
    if bits & 0x180 == 0x100 {
        return false;
    }
    if bits & 0x400000 != 0 && ctx.to_target.is_none() {
        return false;
    }
    if bits & (0x20 | 0x40 | 0x80000) != 0 {
        match ctx.to_target {
            None => {
                if bits & (0x20 | 0x80000) != 0 {
                    return false;
                }
            }
            Some(d) => {
                let close = d.length_squared() <= CLOSE_RANGE * CLOSE_RANGE;
                if bits & 0x40 != 0 && close {
                    return false;
                }
                if bits & (0x20 | 0x80000) != 0 && !close {
                    return false;
                }
            }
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

/// The state machine's own data (`Mob +0x15c0` and the state objects'
/// members). Plain values, so it snapshots with the fighter.
#[derive(Debug, Clone, PartialEq)]
pub struct MobShareState {
    pub id: MobStateId,
    /// `Mob +0x15c4`.
    pub prev_id: MobStateId,
    /// `m_stateTimer14`, seconds.
    pub timer: f32,
    /// `m_jumpHoldLatch24`.
    jump_hold_latch: bool,
    /// Fw `m_pendingEndBac2c`.
    pending_end_bac: i32,
    /// Run `m_rising30` / `m_falling34`.
    rising: bool,
    falling: bool,
    /// BoostDash `m_dashDir30`.
    dash_dir: Vec3,
    /// Jump `m_heldTime38`.
    held_time: f32,
}

impl Default for MobShareState {
    fn default() -> Self {
        Self {
            id: MobStateId::Fw,
            prev_id: MobStateId::Fw,
            timer: 0.0,
            jump_hold_latch: false,
            pending_end_bac: -1,
            rising: false,
            falling: false,
            dash_dir: Vec3::ZERO,
            held_time: 0.0,
        }
    }
}

impl Checksum for MobStateId {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for MobShareState {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            prev_id,
            timer,
            jump_hold_latch,
            pending_end_bac,
            rising,
            falling,
            dash_dir,
            held_time,
        } = self;
        id.checksum(h);
        prev_id.checksum(h);
        timer.checksum(h);
        jump_hold_latch.checksum(h);
        pending_end_bac.checksum(h);
        rising.checksum(h);
        falling.checksum(h);
        dash_dir.checksum(h);
        held_time.checksum(h);
    }
}

/// Which of a (ground, air) pair applies.
fn pick(pair: [i32; 2], airborne: bool) -> i32 {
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
    }

    /// Starts an action by absolute id; its hitboxes may hit everyone again.
    fn start_action(&mut self, action_id: i32) {
        self.hits_dealt.clear();
        self.mob_action.start_action(action_id);
    }

    /// Whether a share-state action id exists (see [`Fighter::play`]).
    fn has_share_action(&self, action_id: i32) -> bool {
        let base = self.mob_action.bac().share_base;
        self.mob_action.has_action(action_id + base)
    }

    fn set_airborne(&mut self) {
        self.airborne = true;
    }

    fn set_grounded(&mut self) {
        self.airborne = false;
    }

    fn cur_action(&self) -> i32 {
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
    fn move_input_dir(&self) -> Vec3 {
        let s = self.stick_world;
        Vec3::new(s.x, 0.0, s.z).normalize_or_zero()
    }

    /// `MobSetFaceDir` (0x1400d8e90), yaw only.
    fn face_dir(&mut self, dir: Vec3) {
        let flat = Vec3::new(dir.x, 0.0, dir.z);
        if flat.length_squared() > 1e-6 {
            self.facing = flat.normalize();
        }
    }

    /// Turns toward `dir` by `blend` of the way this frame.
    fn turn_toward(&mut self, dir: Vec3, blend: f32) {
        let flat = Vec3::new(dir.x, 0.0, dir.z);
        if flat.length_squared() > 1e-6 {
            let to = flat.normalize();
            let mixed = self.facing.lerp(to, blend);
            self.facing = if mixed.length_squared() > 1e-6 {
                mixed.normalize()
            } else {
                to
            };
        }
    }

    fn to_target(&self) -> Option<Vec3> {
        self.target.map(|t| t - self.position)
    }

    /// `FaceTarget`, yaw only.
    fn face_target(&mut self) {
        if let Some(d) = self.to_target() {
            self.face_dir(d);
        }
    }

    /// `MobCheckGroundContact` (0x1400c3b30): within 0.2 m of the floor the
    /// fighter was last constrained to, and not on the way up.
    fn on_ground(&self) -> bool {
        self.altitude() <= GROUND_CONTACT && !(self.airborne && self.velocity.y > 0.0)
    }

    /// Height of the body's feet above the floor below.
    pub fn altitude(&self) -> f32 {
        self.position.y - crate::FIGHTER_HALF_HEIGHT - self.floor
    }

    fn can_cancel(&self, mask: u32) -> bool {
        self.command
            .can_cancel_category(mask, false, &self.mob_view())
    }

    // ------------------------------------------------------------------
    // MobStateShareBase
    // ------------------------------------------------------------------

    /// `CanEnterBoostDash` (0x140118640).
    fn can_enter_boost_dash(&self) -> bool {
        !self.held(btn::SKILL_MOD) && self.command.is_boost_held() && self.stick_tilted(RUN_TILT)
    }

    /// `CanEnterFall` (0x140118760).
    fn can_enter_fall(&self) -> bool {
        self.airborne && !self.super_chord_held() && self.command.is_descend_triggered()
    }

    /// `CanEnterGuard` (0x140118940).
    fn can_enter_guard(&self) -> bool {
        self.has_share_action(pick(cmn::GUARD_START, self.airborne)) && self.command.is_guard_held()
    }

    /// `CanEnterJumpHeld` (0x1401189f0).
    fn can_enter_jump_held(&self) -> bool {
        !self.super_chord_held() && self.command.is_ascend_held()
    }

    /// `CanEnterJumpPressed` (0x140118ab0).
    fn can_enter_jump_pressed(&self) -> bool {
        !self.super_chord_held() && self.command.is_ascend_pressed()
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
        if other(Jump) && self.can_enter_jump_pressed() && !self.airborne {
            return Some(Jump);
        }
        if other(Fall) && self.can_enter_fall() {
            return Some(Fall);
        }
        if other(Rise) && self.airborne && self.can_enter_jump_held() && !skip_rise {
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
        None
    }

    /// `CheckMovementOrIdle` (0x14011b7b0).
    fn check_movement_or_idle(&self) -> MobStateId {
        self.check_movement_transition(false, false)
            .unwrap_or(MobStateId::Fw)
    }

    /// `CheckCancelTransition` (0x14011b170): what the current action's
    /// cancel windows let the player switch to.
    fn check_cancel_transition(&mut self) -> Option<MobStateId> {
        use MobStateId::*;
        let st = self.state.id;
        let mut allow_held = !matches!(st, Jump | Rise | Fall | BoostDash);

        if self.can_cancel(0x0002) {
            if self.super_chord_held() {
                allow_held = false;
            }
            if let Some(next) = self.check_movement_transition(true, false)
                && (next != Jump || !self.airborne)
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
                if (allow_held && self.can_enter_jump_held()) || self.can_enter_jump_pressed() {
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
            if !self.held(btn::SKILL_MOD) {
                let triggered = if self.command.is_boost_pressed_buffered() {
                    self.stick_tilted(RUN_TILT)
                } else if self.command.is_boost_held() {
                    self.command.is_stick_tilt_edge(RUN_TILT)
                } else {
                    false
                };
                if triggered {
                    return Some(BoostDash);
                }
            }
        }
        None
    }

    fn guard_ids(&self) -> (i32, i32, i32) {
        (
            pick(cmn::GUARD_START, self.airborne),
            pick(cmn::GUARD_LOOP, self.airborne),
            pick(cmn::GUARD_END, self.airborne),
        )
    }

    fn idle_id(&self) -> i32 {
        if self.airborne {
            cmn::IDLE_AIR
        } else {
            cmn::IDLE_GROUND
        }
    }

    // ------------------------------------------------------------------
    // The machine
    // ------------------------------------------------------------------

    /// Starts a BCM command's action: the game's switch to
    /// `MobShareStateSkill`.
    pub(crate) fn enter_skill(&mut self, action_id: i32) {
        self.change_state(MobStateId::Skill);
        // BCM results are absolute ids (see `command_action_id`).
        self.start_action(action_id);
    }

    /// `Mob::ChangeState`: the old state's exit, then the new one's entry.
    pub(crate) fn change_state(&mut self, next: MobStateId) {
        if self.state.id == MobStateId::Skill && next != MobStateId::Skill {
            // Back to neutral: the BCM tree restarts from its root.
            self.command.reset_bcm_state();
        }
        self.state.prev_id = self.state.id;
        self.state.id = next;
        self.state.timer = 0.0;
        self.move_velocity = Vec3::ZERO;
        self.move_heading = None;
        match next {
            MobStateId::Fw => self.fw_enter(),
            MobStateId::Run => self.run_enter(),
            MobStateId::Jump => self.jump_enter(),
            MobStateId::Rise => self.rise_enter(),
            MobStateId::Fall => self.fall_enter(),
            MobStateId::BoostDash => self.boost_dash_enter(),
            MobStateId::Guard => self.guard_enter(),
            MobStateId::Skill => {}
        }
    }

    /// One tick of the current state's `OnUpdate`, then any state change
    /// it asks for.
    pub(crate) fn update_state(&mut self, dt: f32) {
        let next = match self.state.id {
            MobStateId::Fw => self.fw_update(),
            MobStateId::Run => self.run_update(dt),
            MobStateId::Jump => self.jump_update(dt),
            MobStateId::Rise => self.rise_update(),
            MobStateId::Fall => self.fall_update(),
            MobStateId::BoostDash => self.boost_dash_update(),
            MobStateId::Guard => self.guard_update(),
            MobStateId::Skill => self.skill_update(),
        };
        if let Some(next) = next {
            self.change_state(next);
        }
    }

    // Fw (0x14012bf00 / 0x14012c110) ------------------------------------

    fn fw_enter(&mut self) {
        self.state.pending_end_bac = -1;
        let mut bac = self.idle_id();
        if self.state.prev_id == MobStateId::Guard {
            let (_, _, end) = self.guard_ids();
            if end != self.cur_action() && self.has_share_action(end) {
                bac = end;
                self.state.pending_end_bac = end;
            }
        }
        self.play(bac);
    }

    fn fw_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_movement_transition(false, false) {
            return Some(next);
        }
        let finished = self.mob_action.is_current_anim_finished();
        if self.state.pending_end_bac >= 0 && self.state.pending_end_bac == self.cur_action() {
            if finished {
                self.play(self.idle_id());
                self.state.pending_end_bac = -1;
            }
        } else if finished {
            self.play(self.idle_id());
            self.state.pending_end_bac = -1;
        }
        let on_ground = self.on_ground();
        if self.airborne && on_ground {
            self.set_grounded();
            self.play(cmn::IDLE_GROUND);
        } else if !self.airborne && !on_ground {
            self.set_airborne();
            self.play(cmn::IDLE_AIR);
        }
        self.face_target();
        None
    }

    // Run (0x140132180 / 0x1401322f0) ------------------------------------

    fn run_enter(&mut self) {
        self.state.rising = self.state.prev_id == MobStateId::Rise;
        self.state.falling = self.state.prev_id == MobStateId::Fall;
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

    /// `SelectMoveBac` (0x1401325f0), without the lock-on distance rules:
    /// with no target the fighter runs or flies freely, with one it moves
    /// relative to the target in the air. A finished non-looping action is
    /// replayed (the game's move actions loop).
    fn run_select_move_bac(&mut self, entering: bool) {
        if !entering && self.state.timer < RUN_RESELECT_SECONDS {
            return;
        }
        let dir = self.move_input_dir();
        let bac = match self.to_target() {
            None => {
                if self.state.rising || self.state.falling || !self.on_ground() {
                    self.set_airborne();
                } else {
                    self.set_grounded();
                }
                if self.airborne {
                    cmn::MOVE_AIR
                } else {
                    cmn::MOVE_GROUND
                }
            }
            Some(to_target) => {
                self.set_airborne();
                match classify_relative_dir4(to_target, dir) {
                    0 => cmn::MOVE_AIR,
                    c => cmn::STRAFE[c as usize - 1],
                }
            }
        };
        if bac == self.cur_action() && !self.mob_action.is_current_anim_finished() {
            return;
        }
        self.state.timer = 0.0;
        self.play(bac);
        if self.target.is_none() {
            self.face_dir(dir);
        }
    }

    /// `UpdateFacing` (0x14012e720) and the `Mob` turn toward the stick.
    fn run_update_facing(&mut self) {
        if self.target.is_some() {
            self.face_target();
            // Locked on, the body faces the target and the move clip
            // (forward, back or side) carries it along the stick.
            let dir = self.move_input_dir();
            if dir != Vec3::ZERO {
                self.move_heading = Some(dir);
            }
        } else {
            // `GetElapsedTime` (0x1401320a0): the turn blend per frame.
            let blend = if self.airborne { 0.125 } else { 0.25 };
            self.turn_toward(self.move_input_dir(), blend);
        }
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

    // Jump (stand-in, see the module docs) ------------------------------

    fn jump_enter(&mut self) {
        self.state.held_time = 0.0;
        self.set_airborne();
        self.play(cmn::RISE);
    }

    fn jump_update(&mut self, dt: f32) -> Option<MobStateId> {
        if self.command.is_ascend_held() {
            self.state.held_time += dt;
        } else {
            self.state.held_time = 0.0;
        }
        self.state.timer += dt;
        if let Some(next) = self.check_cancel_transition()
            && next != MobStateId::Jump
        {
            return Some(next);
        }
        if self.can_enter_fall() {
            return Some(MobStateId::Fall);
        }
        if self.state.held_time > JUMP_RISE_HOLD_SECONDS {
            return Some(MobStateId::Rise);
        }
        if !self.command.is_ascend_held() && self.state.timer > JUMP_RISE_HOLD_SECONDS {
            return Some(self.check_movement_or_idle());
        }
        self.vertical_fallback(1.0);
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
        self.vertical_fallback(1.0);
        None
    }

    // Fall (0x14012b780 / 0x14012b7f0) -----------------------------------

    fn fall_enter(&mut self) {
        self.play(cmn::FALL);
    }

    fn fall_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if !self.command.is_descend_held() {
            return Some(self.check_movement_or_idle());
        }
        if self.stick_tilted(RUN_TILT) {
            return Some(MobStateId::Run);
        }
        if self.on_ground() {
            // The game plays a landing action (`MobStateSelectLandingBac`,
            // not decompiled) and leaves when it ends.
            self.set_grounded();
            return Some(self.check_movement_or_idle());
        }
        if self.mob_action.is_current_anim_finished() {
            self.play(cmn::FALL);
        }
        self.vertical_fallback(-1.0);
        None
    }

    /// Rise/Fall stand-in: if this tick's action brings no vertical motion,
    /// move at Run's vertical speed.
    fn vertical_fallback(&mut self, sign: f32) {
        let carried = self.mob_action.root_motion().y != 0.0
            || self.mob_action.movement().is_some_and(|m| m.y != 0.0);
        self.move_velocity = if carried {
            Vec3::ZERO
        } else {
            Vec3::Y * (VERTICAL_SPEED * sign)
        };
    }

    // BoostDash (0x140123000 / 0x140123350) ------------------------------

    fn boost_dash_enter(&mut self) {
        self.play(cmn::BOOST_START);
        self.state.dash_dir = self.move_input_dir();
        let dir = self.state.dash_dir;
        self.face_dir(dir);
    }

    fn is_boost_stop_action(&self) -> bool {
        let cur = self.cur_action();
        cur == cmn::BOOST_STOP
            || [
                cmn::STEP_FWD,
                cmn::STEP_BACK,
                cmn::STEP_SIDE2,
                cmn::STEP_SIDE3,
            ]
            .iter()
            .any(|p| p.contains(&cur))
    }

    fn boost_dash_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.is_boost_stop_action() && self.mob_action.is_current_anim_finished() {
            return Some(self.check_movement_or_idle());
        }
        if self.cur_action() == cmn::BOOST_START {
            if !self.can_enter_boost_dash() {
                // Let go during the start: a step in the dash direction.
                self.boost_dash_step();
            } else if self.mob_action.is_current_anim_finished() {
                self.set_airborne();
                self.play(cmn::BOOST_LOOP);
            }
        }
        if self.cur_action() == cmn::BOOST_LOOP {
            if !self.stick_tilted(RUN_TILT) {
                self.play(cmn::BOOST_STOP);
            } else {
                // `BoostDashUpdateSteering` (0x140123f30) is not decompiled:
                // steer toward the stick at the state's turn blend.
                self.turn_toward(self.move_input_dir(), 0.125);
            }
        }
        if self.is_boost_stop_action()
            && self.target.is_some()
            && self.cur_action() != cmn::BOOST_STOP
        {
            self.face_target();
        }
        None
    }

    /// The step branch of `OnUpdate`: the step action, picked by where the
    /// dash points relative to the target, and a facing that makes the
    /// side and back steps travel along the dash.
    fn boost_dash_step(&mut self) {
        let mut dir = self.state.dash_dir;
        let mut step = cmn::STEP_FWD[1];
        if let Some(to_target) = self.to_target() {
            match classify_relative_dir4(dir, to_target) {
                1 => {
                    step = cmn::STEP_BACK[1];
                    dir = -dir;
                }
                2 => {
                    dir = Vec3::new(-dir.z, dir.y, dir.x);
                    step = cmn::STEP_SIDE2[1];
                }
                3 => {
                    dir = Vec3::new(dir.z, dir.y, -dir.x);
                    step = cmn::STEP_SIDE3[1];
                }
                _ => {}
            }
        }
        self.face_dir(dir);
        self.set_airborne();
        self.play(step);
    }

    // Guard (0x14012c6a0 / 0x14012c780) ----------------------------------

    fn guard_enter(&mut self) {
        let (start, loop_id, _) = self.guard_ids();
        if loop_id != self.cur_action() {
            if self.has_share_action(start) && self.state.prev_id != MobStateId::Guard {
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
        self.face_target();
        None
    }

    // Skill ----------------------------------------------------------------

    /// `MobShareStateSkill` reduced to its exits: the action's cancel
    /// windows, and neutral once the action ends.
    fn skill_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if !self.mob_action.is_active() || self.mob_action.is_finished() {
            return Some(self.check_movement_or_idle());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::command::FlickAssist;
    use crate::fighter::Team;
    use crate::input::PlayerInput;
    use crate::pad::PadLayout;
    use crate::scenario::demo_bac_set;
    use crate::terrain::Terrain;
    use crate::{FIGHTER_HALF_HEIGHT, FIXED_DT};

    /// A fighter on flat ground with the demo `CMN.bac`, reading BCM bits
    /// straight from the input.
    fn fighter() -> Fighter {
        let mut f = Fighter::new(0, "test", Team::Alpha, Vec3::Y * FIGHTER_HALF_HEIGHT);
        f.set_bac(Arc::new(demo_bac_set()));
        f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        f
    }

    fn tick(f: &mut Fighter, buttons: u32, stick_y: i8, target: Option<Vec3>) {
        let input = PlayerInput {
            buttons,
            stick_y,
            ..Default::default()
        };
        f.update_command(&input, target);
        let from = f.position;
        f.apply_input(&input, FIXED_DT);
        f.constrain(from, &Terrain::flat(0.0), 1000.0, 100.0);
    }

    fn ticks(f: &mut Fighter, n: usize, buttons: u32, stick_y: i8) {
        for _ in 0..n {
            tick(f, buttons, stick_y, None);
        }
    }

    #[test]
    fn idle_then_run_along_the_stick() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        assert_eq!(f.state.id, MobStateId::Fw);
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
        assert_eq!(f.state.id, MobStateId::Fw);
    }

    #[test]
    fn locked_on_flight_moves_along_the_stick() {
        let mut f = fighter();
        let target = Some(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 20.0));
        let input = PlayerInput {
            stick_x: 127,
            ..Default::default()
        };
        let start = f.position;
        for _ in 0..30 {
            f.update_command(&input, target);
            let from = f.position;
            f.apply_input(&input, FIXED_DT);
            f.constrain(from, &Terrain::flat(0.0), 1000.0, 100.0);
        }
        assert_eq!(f.state.id, MobStateId::Run);
        assert!(f.facing.z > 0.9, "faces the target: {}", f.facing);
        let moved = f.position - start;
        assert!(moved.x > 2.0 && moved.z.abs() < 1.0, "moved {moved}");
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
    }

    #[test]
    fn bcm_activator_conditions_follow_the_exe() {
        let near = ActivatorContext {
            airborne: false,
            to_target: Some(Vec3::new(0.0, 0.0, 3.0)),
        };
        let far = ActivatorContext {
            airborne: false,
            to_target: Some(Vec3::new(0.0, 0.0, 30.0)),
        };
        assert!(activator_conditions_allow(0, &far));
        assert!(activator_conditions_allow(0x20, &near));
        assert!(!activator_conditions_allow(0x20, &far));
        assert!(activator_conditions_allow(0x40, &far));
        assert!(!activator_conditions_allow(0x40, &near));
        // Transformed-only entries never fire for a base-form fighter.
        assert!(!activator_conditions_allow(0x100, &near));
        assert!(activator_conditions_allow(0xc00, &near));
        assert!(!activator_conditions_allow(0x2, &near));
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
        assert_eq!(f.state.id, MobStateId::Fw);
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
        assert_eq!(f.state.id, MobStateId::Fw);

        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 20, btn::BOOST, 127);
        assert_eq!(f.cur_action(), cmn::BOOST_LOOP);
        ticks(&mut f, 1, btn::BOOST, 0);
        assert_eq!(f.cur_action(), cmn::BOOST_STOP);
    }

    #[test]
    fn tapped_step_beside_a_target_is_a_side_step() {
        let mut f = fighter();
        let target = Some(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 20.0));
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
    fn jump_then_rise_then_fall_and_land() {
        let mut f = fighter();
        ticks(&mut f, 2, 0, 0);
        ticks(&mut f, 1, btn::JUMP | btn::ASCEND, 0);
        assert_eq!(f.state.id, MobStateId::Jump);
        ticks(&mut f, 30, btn::JUMP | btn::ASCEND, 0);
        assert_eq!(f.state.id, MobStateId::Rise);
        assert!(f.altitude() > 2.0, "altitude {}", f.altitude());
        ticks(&mut f, 2, 0, 0);
        assert_eq!(f.state.id, MobStateId::Fw);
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
        assert_eq!(f.state.id, MobStateId::Fw);
        assert_eq!(f.cur_action(), cmn::IDLE_GROUND);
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
        assert_eq!(f.state.id, MobStateId::Fw);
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
}
