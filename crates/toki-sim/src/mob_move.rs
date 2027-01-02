//! How a fighter's body moves and turns: `Mob::ApplyMovement` (0x1400d2470),
//! the homing path (`Mob::StartPath` 0x1400d72e0, 0x1400e8ec0), warps
//! (0x1400e2f80), target tracking and the eased yaw and pitch (`Mob +0x1cb0`).
//!
//! The share states ([`crate::mob_state`]) and the BAC timeline
//! ([`crate::mob_action`]) decide what to do; this module carries it out.
//!
//! Differences from the game:
//! - Paths to quest goals (flag 0x40) and warps to partners or fixed places
//!   are not ported.
//! - `StartPath` sweeps the body's own shape to where the target will be;
//!   this sweeps a sphere of the body's radius.

use glam::Vec3;
use toki_formats::bac::{
    BacFunction, BacHomingMovement, BacItemHeader, BacTargetColFlags, BacThrowHandler, BacTracking,
    BacTypeItems,
};
use toki_formats::chara_stats::CharaStats;

use crate::chara_collision::{DEFAULT_PHYS_MASS, HEAVY_PHYS_MASS};
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::grab::{PendingGrabDamage, hold_flags, step_flags};
use crate::math;
use crate::mob_action::{MovementStep, Trigger};
use crate::mob_state::{MobStateId, ROOT_TURN_MIN};
use crate::mob_stats::MobStats;
use crate::shot::{ActionAfterShots, LAST_SLOT, ShotTime};
use crate::skill_level::LevelChange;
use crate::stage_mesh::GROUND_CONTACT;
use crate::taunt::Taunt;
use crate::terrain::Terrain;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, FIXED_DT};

/// `BacType02Movement` flags.
mod move_flags {
    /// The low nibble picks the space the item moves in.
    pub const MODE_MASK: u32 = 0xf;
    pub const MODE_LOCAL: u32 = 1;
    pub const MODE_WORLD: u32 = 2;
    pub const MODE_STICK: u32 = 4;
    pub const MODE_WARP: u32 = 8;
    /// Turn to the movement.
    pub const TURN: u32 = 0x20;
    /// Level the body out.
    pub const LEVEL: u32 = 0x80;
    /// Leans into the movement, also a level body (`Mob +0x1ce8`).
    pub const LEAN: u32 = 0x8000;
    /// Warps: offset along the line from the target to here.
    pub const WARP_LINE: u32 = 0x100;
    /// Warps: offset along the way the target moves.
    pub const WARP_MOTION: u32 = 0x200;
    /// Only while ascending / descending.
    pub const ASCENDING: u32 = 0x400;
    pub const DESCENDING: u32 = 0x800;
}

/// `BacType14HomingMovement` flags.
mod path_flags {
    pub const FACE: u16 = 0x1;
    pub const CONSTANT_SPEED: u16 = 0x2;
    pub const PITCH: u16 = 0x4;
    /// A bone of the fighter meets one of the target ([`super::HomingPath::bones`]).
    pub const MEET_BONES: u16 = 0x8;
    /// `StartPath` (`0x10`): orient the initial offset along `dest - center`
    /// instead of the target's velocity.
    pub const OFFSET_FROM_LINE: u16 = 0x10;
    pub const FROM_FEET: u16 = 0x20;
}

/// `BacType05Tracking` flags.
mod track_flags {
    pub const NO_YAW: u8 = 0x1;
    /// Also turns to a target behind the body, which others ignore.
    pub const FROM_BEHIND: u8 = 0x4;
    /// Only turns while the target is behind the body.
    pub const ONLY_BEHIND: u8 = 0x8;
    pub const REVERSE_YAW: u8 = 0x10;
    pub const REVERSE_PITCH: u8 = 0x20;
}

/// `BacType0CTargetColFlags` flags.
mod air_flags {
    /// In the air for as long as the item lasts (`Mob +0x54 & 0x20`).
    pub const HOLD: u32 = 0x1;
    /// In the air (`Mob +0x54 & 0x10`).
    pub const AIRBORNE: u32 = 0x2;
}

/// `MobGetJumpDir`'s cosine for movement: about 16.5 degrees.
const MOVE_SNAP_COS: f32 = 0.958_82;
/// `g_mob_path_steps`.
const PATH_STEPS: u32 = 100;
/// How far a path's control point lies past its end.
const CONTROL_REACH: f32 = 1.1;
/// Default turn blend per frame (`GetElapsedTime` of most states).
pub(crate) const TURN_RATE: f32 = 0.5;
/// The share of the lean done per frame.
const LEAN_RATE: f32 = 0.25;
/// `g_mob_pitch_max` (`0x141487c80`): 80 degrees in radians (`Mob::SetPitch`).
pub(crate) const MAX_PITCH: f32 = 1.396_263_4;

/// How far to turn toward something `angle` away. A rate above 1 is no mistake:
/// it throws the body past its goal, further each frame, until the target is
/// behind it, where most attacks stop turning. Jaco's 335 kicks backwards that
/// way. The game keeps angles in steps of 1/65536 of a turn, so one that is
/// exactly right stays so.
fn past_goal(angle: f32, rate: f32) -> f32 {
    const STEPS: f32 = 65536.0 / std::f32::consts::TAU;
    if rate <= 1.0 {
        return angle * rate.max(0.0);
    }
    (angle * STEPS).round() / STEPS * rate
}

/// What a fighter knows about its lock-on target this tick (`Mob +0x2020`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LockTarget {
    pub position: Vec3,
    /// See [`Fighter::center_height`] and [`Fighter::view_height`].
    pub center_height: f32,
    pub view_height: f32,
    /// Its chest ([`Fighter::center`]).
    pub center: Vec3,
    /// Movement over the last tick.
    pub velocity: Vec3,
    /// `Mob +0x1a90`: velocity the target's state set in code (world units/frame).
    pub move_velocity: Vec3,
    pub facing: Vec3,
    pub airborne: bool,
    /// Height of its feet above the floor.
    pub altitude: f32,
    /// `MobStateUtil::CalcThrow`: the velocity its last hit throws it with.
    /// Only set while `move_velocity` is zero.
    pub throw_velocity: Vec3,
    /// `Mob +0x2730`: see [`crate::mob_state::MobShareState::changes`].
    pub state_changes: u32,
    /// `PhysChar::m_ceilingHeightb4`: lowest ceiling above the target.
    pub ceiling: f32,
    /// Attacks do not turn after it ([`crate::mob_action::MobAction::is_untracked`]).
    pub untracked: bool,
    /// An ally that lies there knocked out and can be helped up.
    pub is_fallen_ally: bool,
}

impl LockTarget {
    /// See [`Fighter::middle`].
    pub fn middle(&self) -> Vec3 {
        self.position + Vec3::Y * (self.center_height - FIGHTER_HALF_HEIGHT)
    }
}

impl From<Vec3> for LockTarget {
    /// A target standing still on the ground.
    fn from(position: Vec3) -> Self {
        Self {
            position,
            center_height: FIGHTER_HALF_HEIGHT,
            view_height: 1.0,
            center: position,
            velocity: Vec3::ZERO,
            move_velocity: Vec3::ZERO,
            facing: Vec3::NEG_Z,
            airborne: false,
            altitude: 0.0,
            throw_velocity: Vec3::ZERO,
            state_changes: 0,
            ceiling: position.y + 200.0,
            untracked: false,
            is_fallen_ally: false,
        }
    }
}

impl From<&Fighter> for LockTarget {
    fn from(f: &Fighter) -> Self {
        Self {
            position: f.position,
            center_height: f.center_height,
            view_height: f.view_height,
            center: f.center(),
            velocity: f.velocity * FIXED_DT,
            move_velocity: f.move_velocity,
            facing: f.facing,
            airborne: f.in_air(),
            altitude: f.altitude(),
            throw_velocity: Vec3::ZERO,
            state_changes: f.state.changes,
            ceiling: f.ceiling_height,
            untracked: f.mob_action.is_untracked(),
            is_fallen_ally: false,
        }
    }
}

impl Checksum for LockTarget {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            position,
            center_height,
            view_height,
            center,
            velocity,
            move_velocity,
            facing,
            airborne,
            altitude,
            throw_velocity,
            state_changes,
            ceiling,
            untracked,
            is_fallen_ally,
        } = self;
        position.checksum(h);
        center_height.checksum(h);
        view_height.checksum(h);
        center.checksum(h);
        velocity.checksum(h);
        move_velocity.checksum(h);
        facing.checksum(h);
        airborne.checksum(h);
        altitude.checksum(h);
        throw_velocity.checksum(h);
        state_changes.checksum(h);
        ceiling.checksum(h);
        untracked.checksum(h);
        if *is_fallen_ally {
            is_fallen_ally.checksum(h);
        }
    }
}

/// Where a homing path aims (`BacType14HomingMovement +0x08`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum PathKind {
    /// Where the target will be when the path ends, in a bow to the side.
    Intercept,
    /// The target as it moves, in a straight line.
    Follow,
    /// The target, in a bow that starts out along the body.
    Curve,
    /// Where the target was when the path began, in a straight line.
    Fixed,
}

/// `Mob +0x1bf0`: a path to the lock-on target that a homing item started.
#[derive(Debug, Clone, PartialEq)]
pub struct HomingPath {
    kind: PathKind,
    flags: u16,
    /// Per frame, with [`path_flags::CONSTANT_SPEED`].
    speed: f32,
    /// How many frames the path takes otherwise.
    frames: f32,
    /// Frames to stay on the path at least; how far ahead kind 0 aims.
    lead: f32,
    offset: Vec3,
    start: Vec3,
    /// `MobSub1BF0::m_end40`: current endpoint computed by `StartPath` and
    /// updated each tick in `Func0E8EC0`.
    end: Vec3,
    control: Vec3,
    /// Direction from the start to where the target was.
    way: Vec3,
    /// `MobSub1BF0::m_velocity90`: target's state velocity, refreshed each tick
    /// while non-zero.
    velocity: Vec3,
    /// `MobSub1BF0::m_warps5c`: the target's [`LockTarget::state_changes`]
    /// when the path started.
    target_changes: u32,
    time: f32,
    /// How many of the path's hundredths are behind.
    step: u32,
    /// The body slots, one's own and the target's, that meet on it.
    bones: Option<(i32, i32)>,
    /// What that adds to every point of the path (`BattleWorld::meet_bones`).
    shift: Vec3,
}

impl Checksum for HomingPath {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            kind,
            flags,
            speed,
            frames,
            lead,
            offset,
            start,
            end,
            control,
            way,
            velocity,
            target_changes,
            time,
            step,
            bones,
            shift,
        } = self;
        (*kind as u8).checksum(h);
        flags.checksum(h);
        speed.checksum(h);
        frames.checksum(h);
        lead.checksum(h);
        offset.checksum(h);
        start.checksum(h);
        end.checksum(h);
        control.checksum(h);
        way.checksum(h);
        velocity.checksum(h);
        target_changes.checksum(h);
        time.checksum(h);
        step.checksum(h);
        bones.map(|(own, _)| own).checksum(h);
        bones.map(|(_, target)| target).checksum(h);
        shift.checksum(h);
    }
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// `v` turned about the up axis so that `+Z` moves toward `+X`.
pub(crate) fn rotate_y(v: Vec3, angle: f32) -> Vec3 {
    let (s, c) = math::sin_cos(angle);
    Vec3::new(v.x * c + v.z * s, v.y, v.z * c - v.x * s)
}

/// The angle [`rotate_y`] needs to take flat direction `from` to `to`.
fn yaw_between(from: Vec3, to: Vec3) -> f32 {
    math::atan2(from.z * to.x - from.x * to.z, from.x * to.x + from.z * to.z)
}

/// How far up `dir` points, in radians.
pub(crate) fn pitch_of(dir: Vec3) -> f32 {
    math::atan2(dir.y, flat(dir).length())
}

/// `MobPathOffset`: `offset` to the side (x), up (y) and along (z) a way.
fn along_way(offset: Vec3, way: Vec3) -> Vec3 {
    way * offset.z + Vec3::Y.cross(way) * offset.x + Vec3::Y * offset.y
}

/// `MobBezier`, a quadratic one.
fn bezier(start: Vec3, control: Vec3, end: Vec3, t: f32) -> Vec3 {
    let u = 1.0 - t;
    start * (u * u) + control * (2.0 * u * t) + end * (t * t)
}

impl BattleWorld {
    /// `Mob::Func0E8EC0` with flag 8: a path that leads a bone of the fighter to one of the
    /// target, such as a hand to the chest, instead of its feet to the target's centre.
    pub(crate) fn meet_bones(&mut self, index: usize) {
        let f = &self.fighters[index];
        let Some((own, other)) = f.path.as_ref().and_then(|p| p.bones) else {
            return;
        };
        let slot = |bone: i32| {
            u8::try_from(bone)
                .ok()
                .filter(|&b| b <= LAST_SLOT)
                .map(u16::from)
        };
        let own = slot(own).map_or(f.feet(), |bone| f.slot_world(bone).0);
        let from_feet = f.feet() - own;
        let to_bone = (self.lock_target_of(index).map(|t| &self.fighters[t]))
            .zip(slot(other))
            .map_or(Vec3::ZERO, |(t, bone)| t.slot_world(bone).0 - t.middle());
        if let Some(path) = &mut self.fighters[index].path {
            if path.time == 0.0 {
                path.start_at(own, to_bone);
            }
            path.shift = from_feet + to_bone;
        }
    }

    /// Tells a fighter where its target is by the time that its action moves it.
    pub(crate) fn see_target_move(&mut self, index: usize) {
        let Some(t) = self.lock_target_of(index) else {
            return;
        };
        let (position, velocity) = (self.fighters[t].position, self.fighters[t].move_velocity);
        let f = &mut self.fighters[index];
        let Some(seen) = &mut f.target else { return };
        let moved = position - seen.position;
        (seen.position, seen.move_velocity) = (position, velocity);
        seen.center += moved;
        if f.warp_offset.is_some() {
            f.position += moved;
        }
    }
}

impl Fighter {
    // ------------------------------------------------------------------
    // Facing
    // ------------------------------------------------------------------

    /// `MobSetFaceDir` (0x1400d8e90): the body turns toward `dir` at the
    /// state's turn rate, or at once if `now`.
    pub(crate) fn face_dir(&mut self, dir: Vec3, now: bool) {
        let flat = flat(dir);
        if flat.length_squared() <= 1e-6 {
            return;
        }
        if now {
            self.facing = flat.normalize();
            self.turn = 0.0;
        } else {
            self.turn = yaw_between(self.facing, flat);
        }
    }

    /// `Mob::SetPitch` (0x1400e7950): clamps `pitch` to ±80° (`g_mob_pitch_max`).
    pub(crate) fn set_pitch(&mut self, pitch: f32, now: bool) {
        let clamped = pitch.clamp(-MAX_PITCH, MAX_PITCH);
        self.pitch_to = clamped;
        if now {
            self.pitch = clamped;
        }
    }

    /// `FaceTarget` (0x14011ad60): turns to the lock-on target, in pitch
    /// only when asked to.
    pub(crate) fn face_target(&mut self, pitch: bool, yaw: bool) {
        let Some(d) = self.to_target() else {
            self.pitch_to = 0.0;
            return;
        };
        self.set_pitch(if pitch { pitch_of(d) } else { 0.0 }, false);
        if yaw {
            self.face_dir(d, false);
        }
    }

    /// One tick of the eased turn (`Mob +0x1cb0`).
    pub(crate) fn ease_facing(&mut self) {
        // Leans into what is left of the turn.
        let lean_to = self.turn.clamp(-self.max_lean, self.max_lean);
        self.lean += (lean_to - self.lean) * LEAN_RATE;
        if lean_to == 0.0 && self.lean.abs() < 1e-4 {
            self.lean = 0.0;
        }
        if self.turn != 0.0 {
            let turned = self.turn * self.turn_rate.min(1.0);
            self.facing = rotate_y(self.facing, turned).normalize_or(self.facing);
            self.turn -= turned;
            if self.turn.abs() < 1e-5 {
                self.turn = 0.0;
            }
        }
        self.pitch += (self.pitch_to - self.pitch) * TURN_RATE;
        if self.pitch_to == 0.0 && self.pitch.abs() < 1e-4 {
            self.pitch = 0.0;
        }
    }

    /// Finishes the turn, as starting an action does.
    pub(crate) fn snap_turn(&mut self) {
        if self.turn != 0.0 {
            self.facing = rotate_y(self.facing, self.turn).normalize_or(self.facing);
            self.turn = 0.0;
        }
    }

    /// The facing tilted by the body's pitch.
    pub fn forward(&self) -> Vec3 {
        if self.pitch == 0.0 {
            return self.facing;
        }
        let (s, c) = math::sin_cos(self.pitch);
        self.facing * c + Vec3::Y * s
    }

    /// Character space to world along the whole body, pitch included.
    pub(crate) fn body_to_world(&self, local: Vec3) -> Vec3 {
        let forward = self.forward();
        let right = self.facing.cross(Vec3::Y);
        right * local.x + right.cross(forward) * local.y - forward * local.z
    }

    /// `MobGetJumpDir`: the stick's direction, or the target's if the stick
    /// points within `max_turn_cos` of it.
    pub(crate) fn jump_dir(&self, max_turn_cos: f32) -> Vec3 {
        let input = self.move_input_dir();
        if let Some(d) = self.to_target() {
            let to = flat(d).normalize_or_zero();
            if input.dot(to) > max_turn_cos {
                return to;
            }
        }
        input
    }

    // ------------------------------------------------------------------
    // BAC items that turn or lift the body, or start a path
    // ------------------------------------------------------------------

    /// Runs this tick's ground/air, tracking, warp, homing and drawing
    /// items.
    pub(crate) fn run_body_items(&mut self, terrain: Option<&Terrain>) {
        let bac = std::sync::Arc::clone(self.mob_action.active_bac());
        let Some(entry) = self.mob_action.entry_in(&bac) else {
            return;
        };
        let active = |f: &Self, hdr: &BacItemHeader| {
            let t = f.mob_action.trigger(hdr);
            t.is_active().then_some(t)
        };
        for list in &entry.types {
            match list {
                BacTypeItems::TargetColFlags(v) => {
                    for item in v {
                        if let Some(t) = active(self, &item.hdr) {
                            self.run_air_flags(item, t);
                        }
                    }
                }
                BacTypeItems::Tracking(v) => {
                    for item in v {
                        if active(self, &item.hdr).is_some() {
                            self.run_tracking(item);
                        }
                    }
                }
                BacTypeItems::Movement(v) => {
                    for item in v {
                        if item.flags & move_flags::MODE_MASK == move_flags::MODE_WARP
                            && matches!(
                                active(self, &item.hdr),
                                Some(Trigger::Enter | Trigger::EnterAndExit)
                            )
                        {
                            self.warp(item.flags, Vec3::from(item.vel));
                        }
                        if active(self, &item.hdr).is_some() && self.item_moves(item.flags) {
                            let level = item.flags & move_flags::LEVEL != 0;
                            self.level = level && item.flags & move_flags::LEAN == 0;
                            // A path drops the item's movement, but not this.
                            if level && self.path.is_some() {
                                (self.pitch, self.pitch_to) = (0.0, 0.0);
                            }
                        }
                    }
                }
                BacTypeItems::HomingMovement(v) => {
                    for item in v {
                        match active(self, &item.hdr) {
                            Some(Trigger::Enter | Trigger::EnterAndExit) => {
                                self.start_path(item, terrain);
                            }
                            Some(Trigger::Exit) if item.flags & path_flags::CONSTANT_SPEED != 0 => {
                                self.path = None;
                            }
                            _ => {}
                        }
                    }
                }
                BacTypeItems::Function(v) => {
                    for item in v {
                        if let Some(t) = active(self, &item.hdr) {
                            self.run_physics_function(item, t);
                        }
                    }
                }
                BacTypeItems::Projectile(v) => {
                    for item in v {
                        if matches!(
                            active(self, &item.hdr),
                            Some(Trigger::Enter | Trigger::EnterAndExit)
                        ) {
                            self.request_shot(item);
                        }
                    }
                }
                BacTypeItems::MobStatusFlags(v) => {
                    for item in v {
                        if let Some(t) = active(self, &item.hdr) {
                            self.run_status_flags(item, t);
                        }
                    }
                }
                BacTypeItems::ThrowHandler(v) => {
                    for item in v {
                        if let Some(t) = active(self, &item.hdr) {
                            self.run_throw_handler(item, t);
                        }
                    }
                }
                BacTypeItems::DualSkill(v) => {
                    for item in v {
                        if let Some(t) = active(self, &item.hdr) {
                            self.run_dual_item(item, t);
                        }
                    }
                }
                BacTypeItems::Transparency2(v) => {
                    let frame = self.mob_action.frame() as f32 / 65536.0;
                    for item in v {
                        if active(self, &item.hdr).is_some() {
                            self.sub_buffer.run_item(item, frame);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Type 0x11 `ThrowHandler` (`MobAction::vf27`, `MobAction.cpp:3280`).
    fn run_throw_handler(&mut self, item: &BacThrowHandler, trigger: Trigger) {
        match trigger {
            Trigger::Enter | Trigger::Stay => {
                if self.state.id == MobStateId::LockSkill {
                    if item.flags & hold_flags::BIND_0 != 0 {
                        let offset = Vec3::from(item.pos);
                        self.grab
                            .set_hold(item.bone_user, item.bone_victim, offset, item.flags);
                        if item.flags & hold_flags::KEEP_PITCH == 0 {
                            self.set_pitch(0.0, false);
                        }
                    } else {
                        self.grab.hold.active = false;
                    }
                }
                if item.flags & step_flags::END_MASK != 0 {
                    let mut action = item.bac_entry_id as i32;
                    if action >= 0 {
                        action += self.mob_action.current_bac_base_id();
                    }
                    self.grab.next_action = action;
                    self.grab.end_state = item.end_state;
                    self.grab.step_flags = item.flags;
                }
                if item.flags & step_flags::RESTORE_COLLISION != 0 {
                    self.chara_collision = true;
                    self.grab.restore_partner_collision = true;
                }
            }
            Trigger::Exit | Trigger::EnterAndExit => {
                if item.flags & hold_flags::BIND_0 != 0 {
                    self.grab.hold.active = false;
                }
            }
            Trigger::Inactive => {}
        }
    }

    /// Type 0x0f functions (`MobAction::vf21` & `vf24`).
    fn run_physics_function(&mut self, item: &BacFunction, trigger: Trigger) {
        const GRAB_DAMAGE: u16 = 0x02;
        /// Ki for every frame: spent, or given if negative.
        const KI: u16 = 0x04;
        const TURN_AROUND: u16 = 0x07;
        /// The transformation of the skill that plays, and the end of it.
        const TRANSFORM: u16 = 0x0d;
        const REVERT: u16 = 0x0e;
        /// How long the one held by a throw cannot recover: once per throw,
        /// or again (`0x54`), or with the locks of vanishes and evasive
        /// skills as well (`0x50`).
        const SET_GRAB_STUN: u16 = 0x0b;
        const SET_GRAB_LOCKS: u16 = 0x50;
        const SET_GRAB_STUN_AGAIN: u16 = 0x54;
        /// Stamina for every frame: taken, or given if negative.
        const STAMINA: u16 = 0x16;
        /// For the frames in the first parameter, all enemies have to target
        /// the fighter, or only the one that it targets.
        const TAUNT_ALL: u16 = 0x19;
        const TAUNT: u16 = 0x1a;
        /// The power-up of the skill that plays.
        const SKILL_POWER_UP: u16 = 0x1b;
        /// What to do once the listed shots of the skill that plays are gone:
        /// an action of the same file, and how many frames later.
        const AFTER_SHOTS: u16 = 0x1d;
        const SET_HEAVY_MASS: u16 = 0x21;
        /// No hits until this many frames after the item's start.
        const INVINCIBLE: u16 = 0x37;
        /// The time of all its shots, and of those of one file. Their entries
        /// wait for it to go on with others.
        const SHOTS_TIME: u16 = 0x10;
        const SHOT_TIME: u16 = 0x26;
        /// Lifts the seal of the target (Remote Serious Bomb uses it up).
        const LIFT_SEAL: u16 = 0x38;
        /// Gets the target up, a fallen ally (Flash Revive).
        const REVIVE: u16 = 0x41;
        /// Damage in percent of full health. A negative one cannot knock out.
        const HEALTH_PERCENT: u16 = 0x44;
        /// Gives a percentage of full health back, spread over the item's
        /// frames (Quick Sleep).
        const HEAL: u16 = 0x31;
        /// In a DUAL ultimate, the target's action starts those of the two
        /// who attack, and says how long the target cannot recover.
        const CALL_OWNER: u16 = 0x3a;
        const CALL_PARTNER: u16 = 0x3b;
        const DUAL_STUN: u16 = 0x3e;
        const ENABLE_CHARA_COLLISION: u16 = 0x48;
        const DISABLE_CHARA_COLLISION: u16 = 0x49;
        /// The skill that plays waits for this many seconds.
        const SEAL_SKILL: u16 = 0x4a;
        /// The power-up of this number.
        const POWER_UP: u16 = 0x4c;
        /// Raises the level of a skill, or clears it: its number and category,
        /// by how much, and whether to clear it.
        const SKILL_LEVEL: u16 = 0x4e;
        const IGNORE_HIT_CODE: u16 = 0x63;
        let starting = matches!(trigger, Trigger::Enter | Trigger::EnterAndExit);
        match item.func_type {
            GRAB_DAMAGE if starting => {
                let damage = Some(PendingGrabDamage {
                    amount: item.params[0],
                    no_combo: item.params[1] as i32 != 0,
                    kind: item.params[2] as i32,
                });
                if self.state.id.is_dual() {
                    self.dual.pending_damage = damage;
                } else {
                    self.grab.pending_damage = damage;
                }
            }
            CALL_OWNER if starting => self.dual.calls[0] = true,
            CALL_PARTNER if starting => self.dual.calls[1] = true,
            DUAL_STUN if starting => self.dual.wait = Some(item.params[0]),
            KI => {
                let ki = self.mob_action.passed_frames(&item.hdr, trigger) * item.params[0];
                if ki > 0.0 && !self.keeps_ki() {
                    self.use_ki(ki);
                } else if ki < 0.0 {
                    MobStats::add_ki(&mut self.ki, self.max_ki, -ki);
                }
            }
            TURN_AROUND if starting => {
                let back = -self.facing;
                self.face_dir(back, false);
            }
            SET_GRAB_STUN if starting => {
                self.grab.apply_stun = false;
                self.grab.stun_frames = item.params[0];
            }
            SET_GRAB_LOCKS if starting => {
                self.grab.apply_stun = false;
                self.grab.stun_frames = item.params[0];
                self.damage.vanish_lock = item.params[1];
                self.grab.allow_evasive_after(item.params[2]);
            }
            SET_GRAB_STUN_AGAIN if starting => {
                self.grab.apply_stun = true;
                self.grab.stun_frames = item.params[0];
            }
            STAMINA if !self.stats.is_stamina_broken() => {
                let passed = self.mob_action.passed_frames(&item.hdr, trigger).max(0.0);
                let taken = passed * item.params[0];
                if taken > 0.0 {
                    self.stats.drain_stamina(&mut self.stamina, taken);
                } else {
                    self.gain_stamina_from_action(-taken);
                }
            }
            INVINCIBLE if starting => {
                let since = (self.mob_action.frame() >> 16) - i32::from(item.hdr.start_time);
                let left = item.params[0] - since as f32;
                if left > 0.0 {
                    self.damage.set_invincible(left);
                }
            }
            AFTER_SHOTS if starting => {
                self.shooting.after = Some(ActionAfterShots {
                    action: self.mob_action.current_bac_base_id() + item.params[0] as i32,
                    skill_slot: self.mob_action.active_skill_slot(),
                    delay: item.params[1].trunc() / 60.0,
                    waited: 0.0,
                });
            }
            SHOTS_TIME if starting => self.shooting.times.push(ShotTime {
                bank: None,
                scale: item.params[0],
                duration: 0.0,
                by_speed: false,
            }),
            SHOT_TIME if starting => self.shooting.times.push(ShotTime {
                bank: Some((item.params[1] as i32, item.params[2] as i32)),
                scale: item.params[0],
                duration: item.params[4],
                by_speed: item.params[3] >= 1.0,
            }),
            LIFT_SEAL if starting => self.lifts_seal = true,
            REVIVE if starting => self.revives_target = true,
            HEALTH_PERCENT if starting => {
                let amount = self.max_health * item.params[0] * 0.01;
                if amount < 0.0 {
                    self.stats.apply_damage_without_ko(
                        &mut self.health,
                        self.max_health,
                        -amount,
                        false,
                    );
                } else {
                    self.take_damage(amount, 0.0, false);
                }
            }
            HEAL => {
                let passed = self.mob_action.passed_frames(&item.hdr, trigger).max(0.0);
                let frames = f32::from(item.hdr.duration as u16).max(1.0);
                let amount = self.max_health * item.params[0] * 0.01 * passed / frames;
                self.stats.heal(&mut self.health, self.max_health, amount);
            }
            TAUNT_ALL | TAUNT => {
                let is_on = matches!(trigger, Trigger::Enter | Trigger::Stay);
                self.taunts.own = is_on.then_some(Taunt {
                    everyone: item.func_type == TAUNT_ALL,
                    frames: item.params[0],
                    once: false,
                });
            }
            TRANSFORM if starting => self.transform(item.params[0]),
            SEAL_SKILL if starting && item.params[0] > 0.0 => self.seal_own_skill(item.params[0]),
            REVERT if starting => self.revert_form(),
            SKILL_POWER_UP if starting => {
                let slot = usize::try_from(self.mob_action.active_skill_slot());
                let info = slot.map(|i| self.mob_action.bac().skill_info.get(i));
                if let Ok(Some(Some(skill))) = info
                    && let Some(id) = skill.power_up
                {
                    self.start_power_up(id);
                }
            }
            SKILL_LEVEL if starting => {
                let [number, category, amount, clear, _] = item.params.map(|p| p as i32);
                self.skill_levels.change(LevelChange {
                    number,
                    category,
                    amount: (clear == 0).then_some(amount),
                });
            }
            POWER_UP if starting => self.start_power_up(item.params[0] as i32),
            SET_HEAVY_MASS => match trigger {
                Trigger::Enter | Trigger::Stay => self.phys_mass = HEAVY_PHYS_MASS,
                Trigger::Exit | Trigger::EnterAndExit => self.phys_mass = DEFAULT_PHYS_MASS,
                Trigger::Inactive => {}
            },
            ENABLE_CHARA_COLLISION => self.chara_collision = true,
            DISABLE_CHARA_COLLISION => self.chara_collision = false,
            IGNORE_HIT_CODE if starting && item.params[0] > 0.0 => {
                self.damage.ignored_code_frames = item.params[0];
                self.damage.ignored_code = item.params[1] as i32;
            }
            _ => {}
        }
    }

    /// Type 0x0c.
    fn run_air_flags(&mut self, item: &BacTargetColFlags, trigger: Trigger) {
        let on = matches!(trigger, Trigger::Enter | Trigger::Stay);
        if item.flags & air_flags::HOLD != 0 {
            // A body that is let go high up stays in the air.
            self.airborne |= self.air_lock && !on && self.altitude() > GROUND_CONTACT;
            self.air_lock = on;
        }
        if item.flags & air_flags::AIRBORNE != 0 {
            // The game clears the flag wherever the body is; here a body on
            // foot follows the floor, so it stays up until it is down.
            self.airborne = on || self.altitude() > GROUND_CONTACT;
        }
    }

    /// The way that an attack turns: from its own middle to the target's, or for a target of
    /// another size to as high above its feet as the fighter is tall, 0.9 at most
    /// (`MobTarget::GetFootPos`, 0x14010ea70).
    fn to_tracked(&self) -> Option<Vec3> {
        let t = self.target?;
        let is_melee = (0x12c..=0x199).contains(&self.mob_action.action_id());
        if !is_melee || t.view_height == self.view_height {
            return self.to_target();
        }
        let up = self.view_height.clamp(0.0, 0.9) - FIGHTER_HALF_HEIGHT;
        Some(t.position + Vec3::Y * up - self.middle())
    }

    /// Type 0x05 (0x1400f6c80): turns an attack toward the lock-on target,
    /// or its back for a backhit. What the clip has turned already counts.
    fn run_tracking(&mut self, item: &BacTracking) {
        if !matches!(self.state.id, MobStateId::Skill | MobStateId::LockSkill) {
            return;
        }
        if self.target.is_some_and(|t| t.untracked) {
            return;
        }
        let Some(d) = self.to_tracked() else { return };
        let has = |flag| item.flags & flag != 0;
        let blocked = if self.target_behind {
            !has(track_flags::FROM_BEHIND) && !self.began_from_jump()
        } else {
            has(track_flags::ONLY_BEHIND)
        };
        if blocked {
            return;
        }
        // Right above or below the target (`MobAction::UpdateTracking`) it
        // turns as if it were still where it last was not.
        let (mut to_yaw, mut to_pitch) = (d, d);
        if d.y.abs() > 1.0 && flat(d).length_squared() < 1.0 {
            let goal = self.middle() + d;
            let from = self.tracked_from.unwrap_or(self.position);
            to_yaw = goal - from;
            to_pitch = to_yaw - (self.middle() - self.position);
        } else {
            self.tracked_from = Some(self.position);
        }
        if item.flags & track_flags::NO_YAW == 0 {
            let to = if item.flags & track_flags::REVERSE_YAW != 0 {
                -to_yaw
            } else {
                to_yaw
            };
            if flat(to).length_squared() > 1e-6 {
                let mut turn = yaw_between(self.facing, to);
                let clip = self.mob_action.root_yaw_folded();
                if clip.abs() > ROOT_TURN_MIN {
                    let (s, c) = math::sin_cos(turn - clip);
                    turn = math::atan2(s, c);
                }
                turn = past_goal(turn, item.rate);
                self.facing = rotate_y(self.facing, turn).normalize_or(self.facing);
                self.turn = 0.0;
            }
        }
        if self.in_air() {
            let mut to = pitch_of(to_pitch);
            if item.flags & track_flags::REVERSE_PITCH != 0 {
                to = -to;
            }
            self.set_pitch(self.pitch + past_goal(to - self.pitch, item.rate), false);
        }
    }

    /// Movement mode 8 (0x1400e2f80): puts the body at `offset` from the
    /// target. The offset itself is left for this tick's move, so that the
    /// stage stops it on the way out from the target, as the game's ray
    /// does.
    fn warp(&mut self, flags: u32, offset: Vec3) {
        let Some(t) = self.target else { return };
        let ahead = if flags & move_flags::WARP_LINE != 0 {
            flat(self.position - t.position).normalize_or(t.facing)
        } else if flags & move_flags::WARP_MOTION != 0 {
            (-t.velocity).normalize_or(t.facing)
        } else {
            t.facing
        };
        self.airborne = t.airborne;
        self.floor = t.position.y - FIGHTER_HALF_HEIGHT - t.altitude;
        self.position = t.position;
        self.warp_offset = Some(Self::local_to_world_along(ahead, offset));
    }

    // ------------------------------------------------------------------
    // Homing
    // ------------------------------------------------------------------

    /// `Mob::StartPath` (`0x1400d72e0`). Path points are where the game puts
    /// the feet, but it measures from body centre to body centre.
    fn start_path(&mut self, item: &BacHomingMovement, terrain: Option<&Terrain>) {
        self.path = None;
        let Some(t) = self.target else { return };
        let kind = match item.homing_type {
            0 => PathKind::Intercept,
            1 => PathKind::Follow,
            2 => PathKind::Curve,
            3 => PathKind::Fixed,
            _ => return,
        };
        let start = if kind == PathKind::Fixed || item.flags & path_flags::FROM_FEET != 0 {
            self.position - Vec3::Y * FIGHTER_HALF_HEIGHT
        } else {
            self.middle()
        } + self.warp_offset.unwrap_or_default();
        // One field: a speed, or a frame count kept as an integer.
        let (speed, frames) = if item.flags & path_flags::CONSTANT_SPEED != 0 {
            (item.speed, 0.0)
        } else {
            (0.0, item.speed.to_bits() as i32 as f32)
        };
        if speed <= 0.0 && frames <= 0.0 {
            return;
        }
        // The velocity the target's state set, or else the one its last hit
        // throws it with.
        let velocity = if t.move_velocity != Vec3::ZERO {
            t.move_velocity
        } else {
            t.throw_velocity
        };
        let lead = item.unk10 as f32;
        let offset = Vec3::from(item.offset);
        let mut end = match kind {
            PathKind::Intercept => {
                // Short of whatever is in the way. The target's ceiling only
                // counts from the next tick on.
                let end = t.middle() + velocity * lead.max(0.0);
                match terrain.and_then(|s| s.cast_body(start, end, self.body)) {
                    Some(share) => start + (end - start) * (share * 0.9),
                    None => end,
                }
            }
            PathKind::Follow | PathKind::Curve | PathKind::Fixed => t.middle(),
        };
        if offset != Vec3::ZERO {
            let raw_way = if item.flags & path_flags::OFFSET_FROM_LINE != 0 {
                t.middle() - self.middle()
            } else {
                velocity
            };
            end += along_way(offset, raw_way.normalize_or(t.facing));
        }
        let way = end - start;
        let control = match kind {
            PathKind::Intercept => {
                // 20 degrees to one side, or to the other if the stage is in
                // the way there.
                let turn = math::asin(0.342_020_15);
                let control = start + rotate_y(way, turn) * CONTROL_REACH;
                if terrain.is_some_and(|s| s.blocks_ray(start, control)) {
                    start + rotate_y(way, -turn) * CONTROL_REACH
                } else {
                    control
                }
            }
            PathKind::Follow | PathKind::Fixed => start + way * 0.5,
            PathKind::Curve => {
                // 15 degrees up and to the side of where the body points. The
                // game tests this for walls too, but then takes it anyway.
                let (s, c) = math::sin_cos(0.261_799_4);
                let local = Vec3::new(-c * s, s, -c * c) * way.length();
                start + self.body_to_world(local) * CONTROL_REACH
            }
        };
        self.path = Some(HomingPath {
            kind,
            flags: item.flags,
            speed,
            frames,
            lead,
            offset,
            start,
            end,
            control,
            way: (t.middle() - start).normalize_or(self.facing),
            velocity,
            target_changes: t.state_changes,
            time: 0.0,
            step: 0,
            bones: (item.flags & path_flags::MEET_BONES != 0).then_some((item.unk20, item.unk24)),
            shift: Vec3::ZERO,
        });
    }

    /// This tick's step along the path, or `None` without a path. A path that
    /// ends takes up its last tick: `Mob::Func0E04D0` (`0x1400e04d0`) drops the
    /// action's own movement before it asks the path for a step.
    fn follow_path(&mut self) -> Option<Vec3> {
        let path = self.path.take()?;
        Some(self.path_step(path).unwrap_or_default())
    }

    /// `Mob::Func0E8EC0` (`0x1400e8ec0`): a step along `path`, or `None` once
    /// it is over.
    fn path_step(&mut self, mut path: HomingPath) -> Option<Vec3> {
        let t = self.target?;
        let constant = path.flags & path_flags::CONSTANT_SPEED != 0;
        if t.move_velocity != Vec3::ZERO {
            path.velocity = t.move_velocity;
        }
        // `Func0E8EC0` reads `end = path.m_end40` before the per-kind update;
        // only `curved` (`Follow`, `Fixed`) refreshes `end` for this tick.
        let mut end = path.end;
        match path.kind {
            PathKind::Follow | PathKind::Fixed => {
                if !constant && path.time >= path.lead + path.frames {
                    return None;
                }
                if path.kind == PathKind::Follow {
                    path.end = path.follow_end(&t);
                }
                end = path.end;
                end.y -= self.center_height;
                path.control = (path.start + end) * 0.5;
            }
            PathKind::Intercept => {
                // Once the target changed state the path keeps its last end.
                if path.target_changes == t.state_changes {
                    path.end = path.intercept_end(&t);
                }
                if !constant && path.time >= path.frames && path.time >= path.lead {
                    return None;
                }
            }
            PathKind::Curve => {
                path.end = path.curve_end(&t);
                if !constant && path.time >= path.frames && path.time >= path.lead {
                    return None;
                }
            }
        }
        let at = |u: f32| bezier(path.start, path.control, end, u);
        path.time += 1.0;
        let point = if constant {
            let share = |step: u32| step as f32 / PATH_STEPS as f32;
            let mut step = path.step;
            let mut point = at(share(step));
            let mut length = 0.0;
            while step < PATH_STEPS && length < path.speed {
                step += 1;
                let next = at(share(step));
                length += (next - point).length();
                point = next;
            }
            path.step = step;
            point
        } else {
            at((path.time / path.frames).min(1.0))
        } + path.shift;
        let delta = point + Vec3::Y * FIGHTER_HALF_HEIGHT - self.position;
        let to_goal = t.middle() - (self.middle() + delta);
        if path.flags & path_flags::FACE != 0 {
            self.face_dir(to_goal, false);
        }
        if path.flags & path_flags::PITCH != 0 {
            self.set_pitch(pitch_of(to_goal), false);
        }
        self.path = Some(path);
        Some(delta)
    }

    // ------------------------------------------------------------------
    // Movement
    // ------------------------------------------------------------------

    /// This tick's movement from the action, in world space.
    pub(crate) fn action_move(&mut self) -> Vec3 {
        if let Some(offset) = self.warp_offset.take() {
            self.placed = true;
            return offset;
        }
        if let Some(step) = self.follow_path() {
            self.placed = true;
            return step;
        }
        let preview = std::mem::take(&mut self.preview_move);
        let steps = self.mob_action.movement_steps(preview);
        // `Mob::GetRootMotion` (0x1400e1a80): root bone displacement is
        // rotated by the full body orientation (pitch included).
        let mut delta = self.body_to_world(self.mob_action.root_motion());
        let speed = self.move_speed();
        for mut step in steps {
            step.vel *= speed;
            delta += self.movement_item(&step);
        }
        delta
    }

    /// The fighter's own speed for the movement items of its action
    /// (`Mob::ApplyMovement`, 0x1400d2470). Attacks move everyone alike.
    pub(crate) fn move_speed(&self) -> f32 {
        let action = self.mob_action.action_id() - self.mob_action.bac().share_base;
        match self.state.id {
            MobStateId::Run if !self.in_air() => self.slowed(|s| s.ground_speed),
            MobStateId::Run | MobStateId::Jump | MobStateId::Rise | MobStateId::Fall => {
                self.slowed(|s| s.air_speed)
            }
            MobStateId::BoostDash if (0xd..=0x14).contains(&action) => {
                self.slowed(|s| s.boost_start_speed)
            }
            MobStateId::BoostDash => self.slowed(|s| s.boost_speed),
            _ => 1.0,
        }
    }

    /// One of the fighter's speeds. What slows it counts from the speed it has
    /// without buffs, like the buffs themselves.
    fn slowed(&self, speed: impl Fn(&CharaStats) -> f32) -> f32 {
        let now = speed(&self.chara_stats());
        let rate = self.statuses.slow_rate();
        if rate == 0.0 {
            return now;
        }
        (now + speed(&self.base_stats()) * rate).max(0.0)
    }

    /// Whether a movement item counts at all: some are only for the way up or down.
    fn item_moves(&self, flags: u32) -> bool {
        (flags & move_flags::ASCENDING == 0 || self.state.is_ascending())
            && (flags & move_flags::DESCENDING == 0 || self.state.is_descending())
    }

    /// `Mob::Move` for one item.
    fn movement_item(&mut self, step: &MovementStep) -> Vec3 {
        let flags = step.flags;
        if !self.item_moves(flags) {
            return Vec3::ZERO;
        }
        if flags & move_flags::LEVEL != 0 {
            self.pitch = 0.0;
            self.pitch_to = 0.0;
        }
        match flags & move_flags::MODE_MASK {
            move_flags::MODE_LOCAL => self.body_to_world(step.offset()),
            move_flags::MODE_WORLD => step.offset(),
            move_flags::MODE_STICK => self.stick_move(step),
            // Warps run with the other items.
            _ => Vec3::ZERO,
        }
    }

    /// Movement mode 4: along the stick, or along the body once it turns
    /// to the stick by itself. The stick is read against the camera every
    /// tick, so a held direction turns with the camera. (The game can keep
    /// a direction at `Mob +0x1af0`, but only once its target has changed
    /// for ten ticks on end, `+0x2068`.)
    fn stick_move(&mut self, step: &MovementStep) -> Vec3 {
        let dir = self.jump_dir(MOVE_SNAP_COS);
        let turn = step.flags & move_flags::TURN != 0 && !self.strafing;
        let offset = step.offset();
        let own_way = matches!(self.state.id, MobStateId::Run | MobStateId::BoostDash);
        if turn && own_way {
            self.face_dir(dir, false);
            return self.forward() * -offset.z + Vec3::Y * offset.y;
        }
        let mut way = dir;
        if self.pitch != 0.0 && self.target.is_some() && self.stick_raw.1 > 0 {
            // Forward on the stick follows the pitch, at the same speed.
            way.y = math::sin(self.pitch);
            way = way.normalize_or_zero() * dir.length();
        }
        if turn {
            self.face_dir(way, false);
        }
        way * -offset.z + Vec3::Y * offset.y
    }
}

impl HomingPath {
    /// `StartPath` with flag 8: the path begins at a bone, and leads to one that is `to_bone`
    /// from the middle of the target.
    fn start_at(&mut self, bone: Vec3, to_bone: Vec3) {
        let (old, bend) = (self.end - self.start, self.control - self.start);
        self.start = bone;
        self.end += to_bone;
        let way = self.end - bone;
        // The bend stays on the side that the stage left free.
        let turn = yaw_between(old, way);
        let stretch = way.length() / old.length().max(1e-6);
        self.control = bone + rotate_y(bend, turn) * stretch;
    }

    /// `Func0E8EC0` `case 1` (`Follow`): `goal + offset` in body-center space.
    fn follow_end(&self, t: &LockTarget) -> Vec3 {
        let mut end = t.middle();
        if self.offset != Vec3::ZERO {
            let way = self.velocity.normalize_or_zero();
            end += if way == Vec3::ZERO {
                Fighter::local_to_world_along(t.facing, self.offset)
            } else {
                along_way(self.offset, way)
            };
        }
        end
    }

    /// `Func0E8EC0` `case 0` (`Intercept`): projects `velocity * (lead - time)`
    /// scaled down in 3D so that it ends at `t.ceiling`, then adds `offset`.
    /// Past the lead time the projection points back, as in the game.
    fn intercept_end(&self, t: &LockTarget) -> Vec3 {
        let mut step = self.velocity * (self.lead - self.time);
        let goal = t.middle();
        if goal.y + step.y > t.ceiling && step.y != 0.0 {
            step *= (t.ceiling - goal.y) / step.y;
        }
        let mut end = goal + step;
        if self.offset != Vec3::ZERO {
            let way = self.velocity.normalize_or_zero();
            let dir = if way == Vec3::ZERO || way.y.abs() > 0.95 {
                t.facing
            } else {
                way
            };
            end += along_way(self.offset, dir);
        }
        end
    }

    /// `Func0E8EC0` `case 2` (`Curve`): `goal + offset` along `self.way`.
    fn curve_end(&self, t: &LockTarget) -> Vec3 {
        let mut end = t.middle();
        if self.offset != Vec3::ZERO {
            let way = self.way.normalize_or_zero();
            let dir = if way == Vec3::ZERO || way.y.abs() > 0.95 {
                t.facing
            } else {
                way
            };
            end += along_way(self.offset, dir);
        }
        end
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fighter::Team;
    use crate::input::PlayerInput;
    use crate::mob_action::{BacSet, slot};
    use crate::scenario::{demo_bac, demo_cmn_bac};
    use crate::terrain::Terrain;
    use toki_formats::bac::{BacFile, BacFunction, BacMovement, BacTimeScale, BacTracking};

    /// Demo action the tests put their items on.
    const ACTION: usize = 20;

    fn hdr(start_time: i16, duration: i16) -> BacItemHeader {
        BacItemHeader {
            start_time,
            duration,
            unk04: 0,
            cond_flags: 0,
        }
    }

    fn with_items(items: Vec<BacTypeItems>) -> BacFile {
        let mut bac = demo_bac();
        bac.entries[ACTION].types.extend(items);
        bac
    }

    /// A fighter at the origin that has just started [`ACTION`].
    fn attacker(items: Vec<BacTypeItems>) -> Fighter {
        let mut f = Fighter::new(0, "test", Team::Alpha, Vec3::Y * FIGHTER_HALF_HEIGHT);
        f.facing = Vec3::Z;
        f.set_bac(Arc::new(BacSet::with_chara(with_items(items))));
        f.state.id = MobStateId::Skill;
        f.play(ACTION as i32);
        f
    }

    fn step(f: &mut Fighter, target: LockTarget) {
        let input = PlayerInput::default();
        f.update_command(&input, Some(target));
        let from = f.position;
        f.apply_input(FIXED_DT);
        f.constrain(from, &Terrain::flat(0.0), 1000.0, 100.0);
    }

    fn function(start: i16, duration: i16, func_type: u16, param: f32) -> BacFunction {
        BacFunction {
            hdr: hdr(start, duration),
            func_type,
            unk0a: 0,
            params: [param, 0.0, 0.0, 0.0, 0.0],
        }
    }

    #[test]
    fn functions_take_stamina_and_health() {
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        let after = |func_type, param| {
            let item = function(2, 3, func_type, param);
            let mut f = attacker(vec![BacTypeItems::Function(vec![item])]);
            (f.stamina, f.health) = (300.0, f.max_health * 0.5);
            f.stats.stamina_regen_move = 1.0;
            for _ in 0..8 {
                step(&mut f, target);
            }
            (f.stamina - 300.0, f.health / f.max_health)
        };
        // An attack regenerates nothing by itself.
        assert_eq!(after(0x16, 10.0), (-30.0, 0.5));
        assert_eq!(after(0x16, -4.0), (12.0, 0.5));
        assert_eq!(after(0x44, 30.0).0, 0.0);
        assert!((after(0x44, 30.0).1 - 0.2).abs() < 1e-5);
        // A negative share is taken off as well, but leaves the fighter standing.
        assert!((after(0x44, -30.0).1 - 0.2).abs() < 1e-5);
        assert_eq!(after(0x44, 60.0).1, 0.0);
        let left = after(0x44, -60.0).1;
        assert!(left > 0.0 && left < 0.001, "{left}");
    }

    #[test]
    fn a_function_heals_over_its_frames() {
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        let healed = |health: f32, ticks: usize| {
            let item = function(2, 10, 0x31, 5.0);
            let mut f = attacker(vec![BacTypeItems::Function(vec![item])]);
            f.health = f.max_health * health;
            for _ in 0..ticks {
                step(&mut f, target);
            }
            f.health / f.max_health
        };
        let half_way = healed(0.5, 7);
        assert!(half_way > 0.51 && half_way < 0.545, "{half_way}");
        assert!((healed(0.5, 20) - 0.55).abs() < 1e-4);
        assert_eq!(healed(0.98, 20), 1.0);
    }

    #[test]
    fn a_function_lifts_the_seal_once() {
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        let mut f = attacker(vec![BacTypeItems::Function(vec![function(
            1, 1, 0x38, 0.0,
        )])]);
        let lifts = (0..8).filter(|_| {
            step(&mut f, target);
            std::mem::take(&mut f.lifts_seal)
        });
        assert_eq!(lifts.count(), 1);
    }

    #[test]
    fn a_function_makes_hits_pass_for_its_frames() {
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        let item = function(2, 1, 0x37, 5.0);
        let mut f = attacker(vec![BacTypeItems::Function(vec![item])]);
        let safe: Vec<bool> = (0..12)
            .map(|_| {
                step(&mut f, target);
                f.damage.invincible_frames > 0.0
            })
            .collect();
        assert_eq!(safe.iter().filter(|s| **s).count(), 5, "{safe:?}");
    }

    #[test]
    fn attacks_do_not_follow_a_side_step() {
        let turned = |untracked| {
            let mut f = attacker(vec![BacTypeItems::Tracking(vec![BacTracking {
                hdr: hdr(0, 20),
                rate: 0.5,
                flags: 0,
                mode: 0,
                pad0e: 0,
            }])]);
            let mut target = LockTarget::from(Vec3::new(5.0, FIGHTER_HALF_HEIGHT, 10.0));
            target.untracked = untracked;
            for _ in 0..5 {
                step(&mut f, target);
            }
            f.facing != Vec3::Z
        };
        assert!(turned(false));
        assert!(!turned(true));

        let item = function(2, 3, crate::mob_action::functions::UNTRACKED, 0.0);
        let mut f = attacker(vec![BacTypeItems::Function(vec![item])]);
        let target = LockTarget::from(Vec3::Z);
        let seen: Vec<bool> = (0..7)
            .map(|_| {
                step(&mut f, target);
                LockTarget::from(&f).untracked
            })
            .collect();
        assert_eq!(seen.iter().filter(|s| **s).count(), 3, "{seen:?}");
    }

    #[test]
    fn a_level_item_keeps_the_body_upright_until_the_next_action() {
        let level = |flags: u32| {
            let mut f = attacker(vec![BacTypeItems::Movement(vec![BacMovement {
                hdr: hdr(0, 3),
                flags,
                vel: [0.0; 3],
                accel: [0.0; 3],
            }])]);
            let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
            for _ in 0..6 {
                step(&mut f, target);
            }
            // As a path does.
            f.set_pitch(-1.0, true);
            f
        };
        assert_eq!(level(0).body_pitch(), -1.0);
        assert_eq!(
            level(move_flags::LEVEL | move_flags::LEAN).body_pitch(),
            -1.0
        );
        let mut f = level(move_flags::LEVEL);
        assert_eq!((f.pitch, f.body_pitch()), (-1.0, 0.0));
        f.start_action(ACTION as i32);
        assert!(!f.level);
    }

    #[test]
    fn a_path_leads_the_middle_of_a_small_fighter_to_that_of_its_target() {
        let mut f = attacker(vec![homing(0.5)]);
        f.center_height = 0.5;
        let mut target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 3.0, 5.0));
        target.center_height = 0.7;
        for _ in 0..40 {
            step(&mut f, target);
        }
        assert!(
            (f.middle().y - target.middle().y).abs() < 0.01,
            "{}",
            f.middle()
        );
        assert!((f.feet().y - 3.2).abs() < 0.01, "{}", f.feet());
    }

    #[test]
    fn a_held_direction_turns_with_the_camera() {
        let mut f = attacker(vec![BacTypeItems::Movement(vec![BacMovement {
            hdr: hdr(0, 100),
            flags: move_flags::MODE_STICK | 0x10,
            vel: [0.0, 0.0, -0.2],
            accel: [0.0; 3],
        }])]);
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 40.0));
        let mut moved = Vec3::ZERO;
        // Holds the stick to the right while the camera turns 90 degrees.
        for i in 0..20 {
            let input = PlayerInput {
                stick_x: 127,
                camera_yaw: (i * 0x400).min(0x4000),
                ..Default::default()
            };
            f.update_command(&input, Some(target));
            moved = f.action_move();
        }
        // Right of a camera that looks along +X.
        assert!(moved.normalize().z < -0.99);
    }

    fn homing(speed: f32) -> BacTypeItems {
        BacTypeItems::HomingMovement(vec![BacHomingMovement {
            hdr: hdr(2, 100),
            homing_type: 1,
            flags: path_flags::FACE | path_flags::CONSTANT_SPEED,
            speed,
            unk10: 0,
            offset: [0.0, 0.0, -1.0],
            unk20: 0,
            unk24: 0,
            pad28: [0; 8],
        }])
    }

    #[test]
    fn homing_follows_a_target_that_moves() {
        let mut f = attacker(vec![homing(1.0)]);
        let mut target = LockTarget::from(Vec3::new(3.0, FIGHTER_HALF_HEIGHT, 15.0));
        for _ in 0..30 {
            target.position.x += 0.1;
            step(&mut f, target);
        }
        // In front of the target, which faces -Z.
        let end = target.position + Vec3::NEG_Z;
        assert!(f.position.distance(end) < 0.2, "{} {end}", f.position);
        assert!(f.facing.x > 0.0);
    }

    #[test]
    fn homing_covers_its_speed_each_frame() {
        let mut f = attacker(vec![homing(0.5)]);
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 30.0));
        for _ in 0..6 {
            step(&mut f, target);
        }
        let before = f.position;
        step(&mut f, target);
        let moved = f.position.distance(before);
        assert!((0.5..0.9).contains(&moved), "{moved}");
    }

    /// As in the last blow of Super Dragon Fist: the path ends on the first
    /// frame of the hitbox, and the lunge of the clip must not carry the fist
    /// past the target on that frame.
    #[test]
    fn the_tick_a_path_ends_on_has_no_other_movement() {
        let BacTypeItems::HomingMovement(mut items) = homing(f32::from_bits(5)) else {
            unreachable!()
        };
        items[0].hdr = hdr(2, 1);
        items[0].flags = 0;
        let lunge = BacTypeItems::Movement(vec![BacMovement {
            hdr: hdr(0, 100),
            flags: move_flags::MODE_LOCAL,
            vel: [0.0, 0.0, -1.0],
            accel: [0.0; 3],
        }]);
        let mut f = attacker(vec![BacTypeItems::HomingMovement(items), lunge]);
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 15.0));
        while f.path.is_none() {
            step(&mut f, target);
        }
        while f.path.is_some() {
            step(&mut f, target);
        }
        let end = target.position + Vec3::NEG_Z;
        assert!(f.position.distance(end) < 1e-3, "{} {end}", f.position);
        step(&mut f, target);
        assert!(f.position.distance(end) > 0.5, "{} {end}", f.position);
    }

    #[test]
    fn a_warp_along_the_line_ends_behind_the_target() {
        let mut f = attacker(vec![BacTypeItems::Movement(vec![BacMovement {
            hdr: hdr(3, 1),
            flags: move_flags::MODE_WARP | move_flags::WARP_LINE,
            vel: [0.0, 0.0, 2.0],
            accel: [0.0; 3],
        }])]);
        let mut target = LockTarget::from(Vec3::new(0.0, 5.0 + FIGHTER_HALF_HEIGHT, 10.0));
        target.airborne = true;
        target.altitude = 5.0;
        for _ in 0..5 {
            step(&mut f, target);
        }
        let end = target.position + Vec3::Z * 2.0;
        assert!(f.position.distance(end) < 1e-3, "{}", f.position);
        assert!(f.in_air());
        assert_eq!(f.velocity, Vec3::ZERO);
    }

    #[test]
    fn a_slowed_action_covers_the_same_ground() {
        let rush = |scale: Option<f32>| {
            let mut items = vec![BacTypeItems::Movement(vec![BacMovement {
                hdr: hdr(2, 8),
                flags: move_flags::MODE_LOCAL,
                vel: [0.0, 0.0, -0.5],
                accel: [0.0; 3],
            }])];
            items.extend(scale.map(|time_scale| {
                BacTypeItems::TimeScale(vec![BacTimeScale {
                    hdr: hdr(2, 8),
                    time_scale,
                }])
            }));
            let mut f = attacker(items);
            for _ in 0..24 {
                step(&mut f, Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 50.0).into());
            }
            f.position.z
        };
        assert!((rush(None) - 4.0).abs() < 1e-3);
        assert!((rush(Some(0.5)) - 4.0).abs() < 1e-3);
        assert!((rush(Some(-3.0)) - 4.0).abs() < 1e-3);
    }

    #[test]
    fn ids_the_character_lacks_come_from_the_common_file() {
        let mut bac = demo_bac();
        bac.entries[7].flags = 0x8000_0000;
        let mut set = BacSet::with_chara(bac);
        assert_eq!(set.resolve(7), None);
        set.slots[slot::CMN] = Some(demo_cmn_bac());
        assert_eq!(set.resolve(7), Some((slot::CMN, 7)));
        assert_eq!(set.resolve(8), Some((slot::CHARA, 8)));
    }

    #[test]
    fn a_body_that_is_let_go_high_up_stays_in_the_air() {
        let airborne_after = |height: f32| {
            let mut f = attacker(vec![BacTypeItems::TargetColFlags(vec![
                BacTargetColFlags {
                    hdr: hdr(0, 3),
                    flags: air_flags::HOLD,
                },
            ])]);
            f.position.y += height;
            for _ in 0..5 {
                step(&mut f, Vec3::Z.into());
            }
            assert!(!f.air_lock);
            f.airborne
        };
        assert!(airborne_after(5.0));
        assert!(!airborne_after(0.0));
    }

    /// Runs a tracking item for ten ticks on a fighter facing +Z.
    fn tracked(flags: u8, target: Vec3) -> Vec3 {
        tracked_at(1.0, flags, target)
    }

    fn tracked_at(rate: f32, flags: u8, target: Vec3) -> Vec3 {
        let mut f = attacker(vec![BacTypeItems::Tracking(vec![BacTracking {
            hdr: hdr(0, 10),
            rate,
            mode: 0,
            flags,
            pad0e: 0,
        }])]);
        for _ in 0..10 {
            f.update_command(&PlayerInput::default(), Some(target.into()));
        }
        f.facing
    }

    #[test]
    fn a_target_behind_is_tracked_only_when_the_item_says_so() {
        let feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
        let (ahead, behind) = (
            feet + Vec3::new(1.0, 0.0, 3.0),
            feet + Vec3::new(1.0, 0.0, -3.0),
        );
        let to = |t: Vec3| flat(t).normalize();
        let same = |a: Vec3, b: Vec3| (a - b).length() < 1e-3;
        assert!(same(tracked(0, ahead), to(ahead)));
        assert_eq!(tracked(0, behind), Vec3::Z);
        assert!(same(tracked(track_flags::FROM_BEHIND, behind), to(behind)));
        // A backhit lines its back up with a target behind it, and strikes
        // away from one ahead.
        let backhit = 0x3c;
        assert!(same(tracked(backhit, behind), -to(behind)));
        assert_eq!(tracked(backhit, ahead), Vec3::Z);
    }

    #[test]
    fn a_rate_over_one_turns_the_back_to_a_target_that_is_off_centre() {
        let feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
        let ahead = feet + Vec3::new(0.0, 0.0, 3.0);
        assert_eq!(tracked_at(5.0, 0, ahead), Vec3::Z);
        let aside = feet + Vec3::new(0.1, 0.0, 3.0);
        assert!(tracked_at(5.0, 0, aside).dot(flat(aside).normalize()) < -0.2);
    }

    #[test]
    fn pitch_clamps_to_80_deg_and_overhead_tracking_preserves_yaw() {
        let mut f = attacker(vec![BacTypeItems::Tracking(vec![BacTracking {
            hdr: hdr(0, 10),
            rate: 1.0,
            mode: 0,
            flags: 0,
            pad0e: 0,
        }])]);
        f.airborne = true;
        f.position = Vec3::new(0.0, 2.0, 0.0);
        f.facing = Vec3::NEG_Z;
        // Target nearly straight overhead (89°): yaw must stay stable and pitch_to must clamp to MAX_PITCH (80°).
        let overhead = LockTarget::from(Vec3::new(0.05, 10.0, 0.05));
        f.update_command(&PlayerInput::default(), Some(overhead));
        assert_eq!(
            f.facing,
            Vec3::NEG_Z,
            "tracking directly below target must not spin yaw"
        );
        assert!(
            f.pitch_to <= MAX_PITCH + 1e-5,
            "pitch_to must clamp to 80 deg, got {}",
            f.pitch_to
        );

        // `face_target` also clamps pitch_to to ±MAX_PITCH.
        f.face_target(true, false);
        assert!((f.pitch_to - MAX_PITCH).abs() < 1e-5);
        f.target = Some(LockTarget::from(Vec3::new(0.0, -20.0, 0.01)));
        f.face_target(true, false);
        assert!((f.pitch_to + MAX_PITCH).abs() < 1e-5);
    }

    #[test]
    fn body_to_world_lifts_forward_motion_when_pitched_up() {
        let mut f = Fighter::new(0, "test", Team::Alpha, Vec3::new(0.0, 2.0, 0.0));
        f.facing = Vec3::NEG_Z;
        f.pitch = std::f32::consts::FRAC_PI_4;
        // Local -Z is forward; pitched +45° up should move equally in +Y and -Z.
        let world = f.body_to_world(Vec3::new(0.0, 0.0, -1.0));
        let half_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        assert!((world.y - half_sqrt2).abs() < 1e-4, "world={world}");
        assert!((world.z + half_sqrt2).abs() < 1e-4, "world={world}");
    }

    #[test]
    fn intercept_path_clamps_projection_to_ceiling_and_tracks_live_move_velocity() {
        // Goku HLLLL (`GOK_PLAYER.bac[343]`) homing item: Intercept (`kind = 0`),
        // `frames = 2`, `lead = 62`, `offset = [0.0, -1.2, 2.0]`, `flags = FACE`.
        // `attacker()` starts at frame 0 before the first `advance()`, so
        // `hdr(1, 1)` triggers on the first `step` tick.
        let intercept = BacTypeItems::HomingMovement(vec![BacHomingMovement {
            hdr: hdr(1, 1),
            homing_type: 0,
            flags: path_flags::FACE,
            speed: f32::from_bits(2),
            unk10: 62,
            offset: [0.0, -1.2, 2.0],
            unk20: 0,
            unk24: 0,
            pad28: [0; 8],
        }]);
        let mut f = attacker(vec![intercept]);
        f.airborne = true;
        f.position = Vec3::new(0.0, 18.0, 0.0);

        let ceiling = 20.0;
        let mut target = LockTarget::from(Vec3::new(0.0, 18.85, 2.0));
        target.airborne = true;
        target.altitude = 18.0;
        target.facing = Vec3::NEG_Z;
        target.ceiling = ceiling;
        // Target initially rising into the ceiling (`GOK_PLAYER.bdm[11]` launch).
        target.move_velocity = Vec3::new(0.0, 0.19, 0.1);

        let terrain = Terrain::flat(0.0);
        // Tick 0..=2: initial projection scales down proportionally in 3D against
        // `target.ceiling` instead of projecting `+0.1 * 62 = +6.2m` past target.
        for tick in 0..3 {
            let input = PlayerInput::default();
            f.update_command_in(&input, Some(target), Some(&terrain));
            if tick == 0 {
                assert!(f.path.is_some(), "Intercept path should start on tick 0");
            }
            let from = f.position;
            f.apply_input(FIXED_DT);
            f.constrain(from, &terrain, 1000.0, ceiling);
            target.position.z += target.move_velocity.z;
            target.position.y = (target.position.y + target.move_velocity.y).min(ceiling - 1.15);
        }
        assert!(
            (f.position.z - target.position.z).abs() < 3.5,
            "3D ceiling clamp must scale horizontal lead too; fighter={}, target={}",
            f.position,
            target.position
        );

        // Target hits ceiling (`vy = 0`) and then falls (`vy = -0.40`): `follow_path`
        // refreshes `path.velocity` from `target.move_velocity` every tick.
        for tick in 3..61 {
            target.move_velocity = if tick < 30 {
                Vec3::new(0.0, 0.0, 0.1)
            } else {
                Vec3::new(0.0, -0.40, 0.1)
            };
            let input = PlayerInput::default();
            f.update_command_in(&input, Some(target), Some(&terrain));
            let from = f.position;
            f.apply_input(FIXED_DT);
            f.constrain(from, &terrain, 1000.0, ceiling);
            target.position += target.move_velocity;
            target.position.y = target.position.y.clamp(FIGHTER_HALF_HEIGHT, ceiling - 1.15);
        }
        // At tick 61 (when `BAC 343` hitbox fires), Goku should sit cleanly in
        // front of Vegeta (within hitbox reach `0.9 + 1.3 + 0.65 = 2.85m`) and
        // slightly below/aligned instead of overshooting off-axis.
        let dist = f.position.distance(target.position);
        assert!(
            dist < 2.5,
            "fighter should be cleanly in hitbox range at lead end; dist={dist}, fighter={}, target={}",
            f.position,
            target.position
        );
        assert!(
            f.position.y < target.position.y,
            "offset.y = -1.2 should place fighter below target center; fighter={}, target={}",
            f.position,
            target.position
        );
    }

    /// Teen Gohan's "5H" and other dashes, with their target thrown away meanwhile.
    #[test]
    fn a_fixed_path_leads_to_where_the_target_was() {
        let BacTypeItems::HomingMovement(mut items) = homing(f32::from_bits(10)) else {
            unreachable!()
        };
        items[0].hdr = hdr(1, 1);
        items[0].homing_type = 3;
        items[0].flags = 0;
        items[0].offset = [0.0; 3];
        let mut f = attacker(vec![BacTypeItems::HomingMovement(items)]);
        let mut target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 5.0));
        let there = target.position;
        for tick in 0..15 {
            step(&mut f, target);
            target.position.x += 0.3;
            if tick == 0 {
                assert!(f.placed && f.position.z > 0.0, "{}", f.position);
            }
        }
        assert!(!f.placed);
        assert!(f.position.distance(there) < 0.4, "{} {there}", f.position);
    }

    #[test]
    fn a_path_leads_to_where_a_thrown_target_is_now() {
        let BacTypeItems::HomingMovement(mut items) = homing(f32::from_bits(10)) else {
            unreachable!()
        };
        items[0].hdr = hdr(1, 1);
        (items[0].homing_type, items[0].flags) = (1, 0);
        (items[0].unk10, items[0].offset) = (0, [0.0; 3]);
        let mut w = BattleWorld::new_training_arena();
        w.fighters[0] = attacker(vec![BacTypeItems::HomingMovement(items)]);
        w.fighters[0].lock_on = Some(1);
        let thrown = &mut w.fighters[1];
        thrown.position = Vec3::new(0.0, 5.0, 8.0);
        thrown.airborne = true;
        thrown.damage.launch_active = true;
        thrown.move_velocity = Vec3::Z * 0.5;
        let mut last = Vec3::ZERO;
        for _ in 0..10 {
            let target = LockTarget::from(&w.fighters[1]);
            w.fighters[0].update_command(&PlayerInput::default(), Some(target));
            let steps = [0, 1].map(|i| w.fighters[i].move_by_state());
            w.see_target_move(0);
            w.fighters[0].move_by_action(steps[0], FIXED_DT);
            last = w.fighters[1].position - w.fighters[0].position;
        }
        assert!(last.length() < 0.05, "{last}");
    }

    #[test]
    fn a_path_can_lead_one_bone_to_another() {
        let BacTypeItems::HomingMovement(mut items) = homing(f32::from_bits(10)) else {
            unreachable!()
        };
        items[0].hdr = hdr(1, 1);
        (items[0].homing_type, items[0].flags) = (0, path_flags::MEET_BONES);
        items[0].offset = [0.0; 3];
        // Bones that the bodies lack count as their feet.
        (items[0].unk20, items[0].unk24) = (14, 1);
        let mut w = BattleWorld::new_training_arena();
        w.fighters[0] = attacker(vec![BacTypeItems::HomingMovement(items)]);
        w.fighters[0].lock_on = Some(1);
        w.fighters[1].position = Vec3::new(0.0, 5.0, 8.0);
        w.fighters[1].airborne = true;
        let target = LockTarget::from(&w.fighters[1]);
        for _ in 0..11 {
            w.fighters[0].update_command(&PlayerInput::default(), Some(target));
            w.meet_bones(0);
            w.fighters[0].apply_input(FIXED_DT);
        }
        // Without the flag, the feet would come to the target's centre.
        let gap = w.fighters[0].feet() - w.fighters[1].feet();
        assert!(gap.length() < 0.05, "{gap}");
    }

    /// An `Intercept` path to 60 frames ahead of the target, over 60 frames.
    fn intercept(offset: [f32; 3], flags: u16) -> BacTypeItems {
        BacTypeItems::HomingMovement(vec![BacHomingMovement {
            hdr: hdr(1, 100),
            homing_type: 0,
            flags,
            speed: f32::from_bits(60),
            unk10: 60,
            offset,
            unk20: 0,
            unk24: 0,
            pad28: [0; 8],
        }])
    }

    #[test]
    fn a_target_without_its_own_velocity_is_met_where_its_last_hit_throws_it() {
        let mut target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        // How far it really moved does not count.
        target.velocity = Vec3::X;
        target.throw_velocity = Vec3::new(0.0, 0.0, 0.1);
        let mut f = attacker(vec![intercept([0.0; 3], 0)]);
        step(&mut f, target);
        let end = f.path.as_ref().unwrap().end;
        assert!(
            (end - (target.position + Vec3::Z * 6.0)).length() < 0.001,
            "{end}"
        );
    }

    #[test]
    fn a_path_keeps_its_end_once_the_target_changes_state() {
        let mut target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        let mut f = attacker(vec![intercept([0.0; 3], 0)]);
        step(&mut f, target);
        target.position.x = 1.0;
        step(&mut f, target);
        let end = f.path.as_ref().unwrap().end;
        assert!((end.x - 1.0).abs() < 0.001);
        target.position.x = 5.0;
        target.state_changes += 1;
        step(&mut f, target);
        assert_eq!(f.path.as_ref().unwrap().end, end);
    }

    #[test]
    fn a_path_bends_to_the_other_side_of_a_wall() {
        let wall = |x: f32| {
            let corners = [(-0.5, 0.0), (20.0, 0.0), (20.0, 8.0), (-0.5, 8.0)];
            let [a, b, c, d] = corners.map(|(z, y)| Vec3::new(x, y, z));
            Terrain::Mesh(crate::stage_mesh::StageMesh::new([[a, b, c], [a, c, d]]).unwrap())
        };
        let target = LockTarget::from(Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 10.0));
        // The bend is 10 * 1.1 * sin(20) = 3.8 to the side.
        for (x, side) in [(2.0, -1.0), (-2.0, 1.0), (5.0, 1.0)] {
            let mut f = attacker(vec![intercept([0.0; 3], 0)]);
            f.update_command_in(&PlayerInput::default(), Some(target), Some(&wall(x)));
            let control = f.path.as_ref().unwrap().control;
            assert!(
                (control.x - side * 3.762).abs() < 0.01,
                "wall {x}: {control}"
            );
        }
    }
}
