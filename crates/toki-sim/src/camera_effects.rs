//! Shakes, timed views and camera offsets that moves and hits start.
//!
//! Ported from the decomp's `CameraBase` (`src/DBXV2/Game/Battle/
//! CameraBase.cpp`): the effects `vf37`-`vf56` and the nine tracks of
//! `UpdateTracks`. Every battle camera of the game has a set of its own.
//!
//! Not ported: the views only skills, demos and Ssp attacks use (`vf44`-
//! `vf47`, `vf57`-`vf61`) and the screen effects that go with some views.
//! `MobBody::GetSpeed` counts as 1, and [`BONE_CHEST`] stands in for the
//! victim's last hit point.

use glam::{Quat, Vec3};
use toki_formats::bac::{BacCamera, camera_flags};

use crate::default_camera::{CameraPose, CameraStage, FREE_FOV_Y, rotation};
use crate::rng::EmRandom;
use crate::{BattleWorld, FIXED_DT, Fighter};

/// Kinds of camera item, also used by damage entries (`CameraEffect`).
pub mod kind {
    pub const SHAKE_WEAK: u16 = 0;
    pub const SHAKE_MIDDLE: u16 = 1;
    pub const SHAKE_STRONG: u16 = 2;
    /// Recorded camera from `CMN.cam.ean`.
    pub const MOTION_CMN: u16 = 3;
    /// Of the scenes in a quest.
    pub const MOTION_EVENT: u16 = toki_formats::event_motions::CAMERA_KIND;
    /// Recorded camera from the character's file.
    pub const MOTION_CHARA: u16 = 4;
    /// Recorded camera from the skill's file.
    pub const MOTION_SKILL: u16 = 5;
    /// Follows a fighter that is knocked away, with a jolt.
    pub const HIT: u16 = 6;
    /// The camera stays where it is.
    pub const FIXED: u16 = 7;
    /// From behind the fighter to a target it threw or launched.
    pub const THROW: u16 = 8;
    /// Close, from behind and to one side, with a jolt.
    pub const BACK: u16 = 10;
    /// From behind and above.
    pub const ABOVE: u16 = 12;
    /// As [`THROW`], always at the usual place.
    pub const THROW_BEHIND: u16 = 13;
    /// Half as strong as [`SHAKE_WEAK`].
    pub const SHAKE_FAINT: u16 = 14;
    pub const SHAKE_VIOLENT: u16 = 15;
    pub const FRONT: u16 = 17;
    /// From behind, following slowly.
    pub const BEHIND: u16 = 18;
    /// From behind towards the middle between the fighters.
    pub const BEHIND_TARGET: u16 = 19;
    /// From beside the two who attack in a DUAL ultimate, to their target.
    pub const SIDE: u16 = 20;
    pub const SWAY_WEAK: u16 = 21;
    pub const SWAY_MIDDLE: u16 = 22;
    pub const SWAY_STRONG: u16 = 23;
    /// The two who attack in a DUAL ultimate, from the side.
    pub const SIDE_PAIR: u16 = 24;
}

/// Body slots (see [`crate::pose`]).
pub(crate) const BONE_CHEST: u16 = 1;
pub(crate) const BONE_HEAD: u16 = 2;
pub(crate) const BONE_NECK: u16 = 3;
pub(crate) const BONE_PELVIS: u16 = 4;
/// `g_x_LND`, on the ground below the fighter.
pub(crate) const BONE_GROUND: u16 = 0x18;

const TINY: f32 = 1.192_092_9e-7;
/// Distance of the close views (`GetView`).
const CLOSE: f32 = 2.0;
/// `g_throwOffset` (0x140f68e20).
const THROW_OFFSET: Vec3 = Vec3::new(0.836_65, 4.802_72, 0.199_77);

const fn bit(kind: u16) -> u32 {
    1 << kind
}

/// Only one of these runs at a time.
const SHAKES: u32 = bit(kind::SHAKE_WEAK)
    | bit(kind::SHAKE_MIDDLE)
    | bit(kind::SHAKE_STRONG)
    | bit(kind::SHAKE_FAINT)
    | bit(kind::SHAKE_VIOLENT)
    | bit(kind::SWAY_WEAK)
    | bit(kind::SWAY_MIDDLE)
    | bit(kind::SWAY_STRONG);

const PORTED: u32 = SHAKES
    | bit(kind::HIT)
    | bit(kind::FIXED)
    | bit(kind::THROW)
    | bit(kind::BACK)
    | bit(kind::ABOVE)
    | bit(kind::THROW_BEHIND)
    | bit(kind::FRONT)
    | bit(kind::BEHIND)
    | bit(kind::BEHIND_TARGET)
    | bit(kind::SIDE)
    | bit(kind::SIDE_PAIR);

/// Views the usual camera does not zoom for (part of 0xf0000540).
const NO_ZOOM: u32 = bit(kind::HIT) | bit(kind::THROW) | bit(kind::BACK);

/// What an effect sees and moves.
pub(crate) struct EffectView<'a> {
    pub world: &'a BattleWorld,
    pub stage: &'a CameraStage,
    /// The view being built (`m_camera008`).
    pub camera: &'a mut CameraPose,
    /// Where the next frame follows from (`m_prevCamera010`).
    pub previous: &'a mut CameraPose,
    pub position_rate: f32,
    pub interest_rate: f32,
    /// The player turns the camera (`IsCameraMoved`).
    pub moved: bool,
}

impl EffectView<'_> {
    fn blocked(&self, from: Vec3, to: Vec3) -> bool {
        self.stage.blocks(&self.world.terrain, from, to)
    }

    /// Puts the camera somewhere, unless a wall is in the way.
    fn go_to(&mut self, from: Vec3, to: Vec3) {
        if !self.blocked(from, to) {
            self.camera.position = to;
            *self.previous = *self.camera;
        }
    }

    /// Shows `interest` from `position`. `false` if a wall is in between.
    fn show(&mut self, position: Vec3, interest: Vec3) -> bool {
        let free = !self.blocked(position, interest);
        if free {
            self.camera.position = position;
            self.camera.interest = interest;
        }
        free
    }
}

/// What the camera has to do after its effects ran.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Aftermath {
    /// Goes on from the effect's view (`vf22`).
    pub look_from: bool,
    /// Goes back to the usual view at once (`vf03`).
    pub jump: bool,
}

/// A hit that starts a view: who was hit, and the way it pushes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Struck {
    pub victim: usize,
    pub direction: Vec3,
}

/// What a view starts from, if it is not just a move's item.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Origin {
    /// The view of a recorded camera that has just been shown.
    Held(CameraPose),
    Hit(Struck),
}

/// `CameraSway`.
#[derive(Debug, Clone, Copy, Default)]
struct Sway {
    time: f32,
    next: Vec3,
    previous: Vec3,
    current: Vec3,
}

/// Swings back to zero: the jolt of a hard hit.
#[derive(Debug, Clone, Copy, Default)]
struct Spring {
    offset: Vec3,
    velocity: Vec3,
}

impl Spring {
    fn push(direction: Vec3) -> Self {
        Self {
            offset: Vec3::ZERO,
            velocity: direction.normalize_or_zero(),
        }
    }

    fn step(&mut self, stiffness: f32) -> Vec3 {
        self.velocity = (self.velocity - self.offset * stiffness) * 0.56;
        self.offset += self.velocity;
        self.offset
    }
}

/// Where the three of a DUAL ultimate were as [`kind::SIDE`] or
/// [`kind::SIDE_PAIR`] began.
#[derive(Debug, Clone, Copy, Default)]
struct Side {
    owner: Vec3,
    partner: Vec3,
    /// Not for the pair.
    target: Option<Vec3>,
}

impl Side {
    /// Position and interest (`vf57`, `vf58`): as far from the middle between
    /// the two as they are from each other.
    fn view(&self) -> (Vec3, Vec3) {
        let between = self.owner - self.partner;
        let length = between.length();
        let dir = between.normalize_or_zero();
        let middle = self.partner + between * 0.5;
        let (side, interest) = match self.target {
            Some(target) if target.distance(middle) >= 0.85 => {
                ((middle - target).normalize(), target)
            }
            Some(target) => (dir.cross(Vec3::Y).normalize_or_zero(), target),
            None => ((-dir).cross(Vec3::Y).normalize_or_zero(), middle),
        };
        (middle + side * length, interest)
    }
}

/// The running effects of one camera. Times are in seconds.
#[derive(Debug, Clone)]
pub(crate) struct CameraEffects {
    /// Only for the look of shakes, so not the battle's source.
    random: EmRandom,
    /// [`camera_flags`] of the last one started.
    flags: u16,
    /// One [`bit`] per effect (`m_effectFlags0e4`).
    running: u32,
    input_time: f32,
    shake_time: f32,
    sway: Sway,
    hit_time: f32,
    hit_spring: Spring,
    /// Fighter index of the one that was hit.
    hit_victim: Option<usize>,
    fixed_time: f32,
    fixed: CameraPose,
    /// `fixed` is a recorded camera's view: roll and FOV too.
    fixed_all: bool,
    throw_time: f32,
    throw_position: Option<Vec3>,
    back_time: f32,
    back_turn: f32,
    back_blend: f32,
    back_spring: Spring,
    above_time: f32,
    front_time: f32,
    behind_time: f32,
    /// The slow follower of [`kind::BEHIND`]: position and interest.
    follower: Option<(Vec3, Vec3)>,
    behind_target_time: f32,
    side_time: f32,
    side: Side,
    /// Added to the camera's follow rates, fading out within a second.
    position_boost: f32,
    position_boost_time: f32,
    interest_boost: f32,
    interest_boost_time: f32,
}

impl Default for CameraEffects {
    fn default() -> Self {
        Self {
            random: EmRandom::new(0x2026),
            flags: 0,
            running: 0,
            input_time: 0.0,
            shake_time: 0.0,
            sway: Sway::default(),
            hit_time: 0.0,
            hit_spring: Spring::default(),
            hit_victim: None,
            fixed_time: 0.0,
            fixed: CameraPose::default(),
            fixed_all: false,
            throw_time: 0.0,
            throw_position: None,
            back_time: 0.0,
            back_turn: 1.0,
            back_blend: 0.0,
            back_spring: Spring::default(),
            above_time: 0.0,
            front_time: 0.0,
            behind_time: 0.0,
            follower: None,
            behind_target_time: 0.0,
            side_time: 0.0,
            side: Side::default(),
            position_boost: 0.0,
            position_boost_time: 0.0,
            interest_boost: 0.0,
            interest_boost_time: 0.0,
        }
    }
}

impl CameraEffects {
    pub fn is_running(&self, kind: u16) -> bool {
        self.running & bit(kind) != 0
    }

    pub fn zooms(&self) -> bool {
        self.running & NO_ZOOM == 0
    }

    /// The follow rates with the boost a view left behind.
    pub fn follow_rates(&self, position: f32, interest: f32) -> (f32, f32) {
        (
            (1.0 - self.position_boost_time) * self.position_boost + position,
            (1.0 - self.interest_boost_time) * self.interest_boost + interest,
        )
    }

    fn slow_down(&mut self, position: f32, interest: f32) {
        self.position_boost = -position;
        self.position_boost_time = 0.0;
        self.interest_boost = -interest;
        self.interest_boost_time = 0.0;
    }

    /// `vf05`, without the tracks.
    pub fn stop_all(&mut self) {
        self.running = 0;
        self.input_time = 0.0;
    }

    pub fn stop(&mut self, kind: u16) {
        self.running &= !bit(kind);
        self.input_time = 0.0;
    }

    /// `vf04`: starts an effect for some seconds.
    pub fn start(
        &mut self,
        kind: u16,
        time: f32,
        flags: u16,
        world: &BattleWorld,
        camera: &CameraPose,
        origin: Option<Origin>,
    ) {
        let (held, struck) = match origin {
            Some(Origin::Held(pose)) => (Some(pose), None),
            Some(Origin::Hit(struck)) => (None, Some(struck)),
            None => (None, None),
        };
        if kind >= 32 || PORTED & bit(kind) == 0 {
            return;
        }
        let Some(mob) = world.fighters.get(world.player_index) else {
            return;
        };
        match kind {
            kind::SWAY_WEAK | kind::SWAY_MIDDLE | kind::SWAY_STRONG => {
                self.sway = Sway::default();
                self.shake_time = time;
            }
            kind::HIT => {
                self.hit_time = time;
                self.hit_spring = Spring::push(self.random_vec());
                self.hit_victim = struck.map(|s| s.victim).or(world.player_target());
            }
            kind::FIXED => {
                self.fixed_time = time;
                self.fixed_all = held.is_some();
                self.fixed = held.unwrap_or(*camera);
            }
            kind::THROW => {
                self.throw_time = time;
                self.throw_position = target(world)
                    .filter(|t| mob.airborne && mob.position.y > t.position.y)
                    .map(|_| {
                        let offset = THROW_OFFSET * mob.view_height;
                        mob.camera_bone(BONE_GROUND) + mob.local_to_world(offset)
                    });
            }
            kind::THROW_BEHIND => {
                self.throw_time = time;
                self.throw_position = None;
            }
            kind::BACK => {
                self.back_time = time;
                self.back_turn = if is_left_of(mob, camera) { -1.0 } else { 1.0 };
                self.back_blend = 0.0;
                self.back_spring = Spring::push(struck.map_or(mob.facing, |s| s.direction));
            }
            kind::ABOVE => self.above_time = time,
            kind::FRONT => self.front_time = time,
            kind::BEHIND => {
                self.behind_time = time;
                self.follower = None;
            }
            kind::BEHIND_TARGET => self.behind_target_time = time,
            kind::SIDE | kind::SIDE_PAIR => {
                let dual = world.dual_attack_of(world.player_index);
                let Some((dual, partner)) = dual.and_then(|d| Some((d, d.partner?))) else {
                    return;
                };
                let at = |i: usize| world.fighters[i].middle();
                self.side = Side {
                    owner: at(dual.owner),
                    partner: at(partner),
                    target: (kind == kind::SIDE).then(|| at(dual.target)),
                };
                self.side_time = time;
            }
            _ => self.shake_time = time,
        }
        if SHAKES & bit(kind) != 0 {
            self.running &= !SHAKES;
        }
        self.flags = flags;
        self.running |= bit(kind);
        self.input_time = 0.0;
    }

    /// `vf37`: runs everything that is on, in the game's order, for a frame.
    pub fn run(&mut self, v: &mut EffectView) -> Aftermath {
        let after = self.run_views(v);
        self.position_boost_time = (self.position_boost_time + FIXED_DT).min(1.0);
        self.interest_boost_time = (self.interest_boost_time + FIXED_DT).min(1.0);
        after
    }

    fn run_views(&mut self, v: &mut EffectView) -> Aftermath {
        let mut after = Aftermath::default();
        if self.running == 0 {
            return after;
        }
        if self.flags & camera_flags::WAIT_FOR_INPUT != 0 {
            if v.moved {
                self.input_time = 0.5;
            }
            self.input_time -= FIXED_DT;
            if self.input_time < 0.0 {
                self.input_time = 0.0;
                return after;
            }
        }
        let world = v.world;
        let Some(mob) = world.fighters.get(world.player_index) else {
            return after;
        };
        if self.is_running(kind::BEHIND) {
            self.behind(v, mob);
        }
        for (shake, scale) in [
            (kind::SHAKE_FAINT, 0.05),
            (kind::SHAKE_WEAK, 0.1),
            (kind::SHAKE_MIDDLE, 0.25),
            (kind::SHAKE_STRONG, 0.5),
            (kind::SHAKE_VIOLENT, 0.95),
        ] {
            if self.is_running(shake) {
                let offset = (self.random_vec() - 0.5) * scale;
                self.shake(v, offset, shake);
            }
        }
        for (sway, scale) in [
            (kind::SWAY_WEAK, 0.25),
            (kind::SWAY_MIDDLE, 0.5),
            (kind::SWAY_STRONG, 1.0),
        ] {
            if self.is_running(sway) {
                let offset = self.sway_offset(scale, 0.1);
                self.shake(v, offset, sway);
            }
        }
        if self.is_running(kind::HIT) {
            self.hit(v, mob);
        }
        for throw in [kind::THROW, kind::THROW_BEHIND] {
            if self.is_running(throw) {
                match target(world) {
                    Some(target) => {
                        self.throw(v, mob, target, throw);
                        after.look_from = true;
                    }
                    None => self.stop(throw),
                }
            }
        }
        if self.is_running(kind::BACK) {
            after.jump = self.back(v, mob);
        }
        if self.is_running(kind::ABOVE) {
            let interest = mob.camera_bone(BONE_PELVIS);
            let dir = (Vec3::Y - mob.facing).normalize_or(Vec3::Y);
            if !v.show(interest + dir * CLOSE, interest) {
                self.above_time = 0.0;
            }
            self.above_time -= FIXED_DT;
            self.stop_after(kind::ABOVE, self.above_time);
        }
        if self.is_running(kind::FRONT) {
            let interest = mob.camera_bone(BONE_PELVIS);
            if !v.show(interest + mob.facing * CLOSE, interest) {
                self.front_time = 0.0;
            }
            self.front_time -= FIXED_DT;
            self.stop_after(kind::FRONT, self.front_time);
        }
        if self.is_running(kind::BEHIND_TARGET) {
            let mut interest = mob.camera_bone(BONE_PELVIS);
            let mut position = interest - mob.facing * CLOSE;
            if let Some(target) = target(world) {
                interest = (mob.feet() + target.feet()) * 0.5;
                position.y = interest.y;
            }
            if !v.show(position, interest) {
                self.behind_target_time = 0.0;
            }
            self.behind_target_time -= FIXED_DT;
            self.stop_after(kind::BEHIND_TARGET, self.behind_target_time);
        }
        for side in [kind::SIDE, kind::SIDE_PAIR] {
            if self.is_running(side) {
                let (position, interest) = self.side.view();
                let is_over = world.dual_attack_of(world.player_index).is_none();
                if is_over || !v.show(position, interest) {
                    self.side_time = 0.0;
                }
                self.side_time -= FIXED_DT;
                self.stop_after(side, self.side_time);
            }
        }
        if self.is_running(kind::FIXED) {
            v.camera.position = self.fixed.position;
            v.camera.interest = self.fixed.interest;
            if self.fixed_all {
                *v.camera = self.fixed;
            }
            self.fixed_time -= FIXED_DT;
            self.stop_after(kind::FIXED, self.fixed_time);
        }
        after
    }

    fn stop_after(&mut self, kind: u16, rest: f32) {
        if rest <= 0.0 {
            self.running &= !bit(kind);
        }
    }

    fn random_vec(&mut self) -> Vec3 {
        let mut next = || self.random.next_f32();
        Vec3::new(next(), next(), next())
    }

    /// The interest moves by all of the offset, the position by a quarter of
    /// it unless the stage is in the way.
    fn shake(&mut self, v: &mut EffectView, offset: Vec3, kind: u16) {
        let position = v.camera.position;
        let moved = position + offset * 0.25;
        if !v.blocked(position, moved) {
            v.camera.position = moved;
        }
        v.camera.interest += offset;
        self.shake_time -= FIXED_DT;
        self.stop_after(kind, self.shake_time);
    }

    /// `vf43`: glides to a new random offset every `period`.
    fn sway_offset(&mut self, scale: f32, period: f32) -> Vec3 {
        if self.sway.time <= 0.0 {
            self.sway.previous = self.sway.next;
            self.sway.next = (self.random_vec() - 0.5) * scale;
            self.sway.time = period;
        }
        let sway = &mut self.sway;
        sway.time -= FIXED_DT;
        let t = 1.0 - (sway.time / period).max(0.0);
        sway.current = sway.previous.lerp(sway.next, t);
        sway.current
    }

    /// `vf48`. The game looks for the fighter in a hit reaction; the sim has
    /// none yet, so the one the hit landed on counts for as long as the
    /// view lasts.
    fn hit(&mut self, v: &mut EffectView, mob: &Fighter) {
        let pair = self.hit_victim.and_then(|i| {
            let victim = v.world.fighters.get(i)?;
            let other = if i == v.world.player_index {
                target(v.world)?
            } else {
                mob
            };
            Some((victim, other))
        });
        if let Some((victim, other)) = pair {
            let offset = self
                .hit_spring
                .step(other.view_height.clamp(0.0, 2.0) * 2.5);
            let chest = victim.camera_bone(BONE_CHEST);
            let middle = ((other.camera_bone(BONE_CHEST) + chest) * 0.5 + chest) * 0.5;
            let middle = v.camera.interest.lerp(middle, 0.3);
            v.camera.interest = middle + offset;
            let position = v.camera.position.lerp(middle, 0.3);
            if !v.blocked(position, middle) {
                v.camera.position = position + offset;
                *v.previous = *v.camera;
            }
        }
        self.hit_time -= FIXED_DT;
        if self.hit_time <= 0.0 {
            // The game ends both together.
            self.running &= !(bit(kind::HIT) | bit(kind::BACK));
            self.slow_down(v.position_rate * 0.5, v.interest_rate * 0.5);
        }
    }

    /// `UpdateThrowView`.
    fn throw(&mut self, v: &mut EffectView, mob: &Fighter, target: &Fighter, kind: u16) {
        let center = mob.camera_bone(BONE_PELVIS);
        let dir = (center - target.camera_bone(BONE_PELVIS)).normalize_or_zero();
        let back = (mob.view_height * 2.8).max(2.5);
        let up = (mob.view_height * 2.3).max(1.0);
        let way = rotation(Vec3::Y, std::f32::consts::FRAC_PI_6) * dir;
        v.go_to(
            v.previous.position,
            center + way * Vec3::new(back, up, back),
        );
        v.camera.interest = target.camera_bone(BONE_PELVIS);
        if let Some(position) = self.throw_position {
            if !mob.airborne {
                self.throw_time = 0.0;
            }
            v.go_to(v.previous.position, position);
            v.camera.interest = target.camera_bone(BONE_CHEST);
        }
        if v.previous.position.distance_squared(v.camera.position) < 9.0 {
            let (last, now) = (*v.previous, &mut *v.camera);
            let (position, interest) = self.follow_rates(v.position_rate, v.interest_rate);
            now.position = now.position.lerp(last.position, 1.0 - position);
            now.interest = now.interest.lerp(last.interest, 1.0 - interest);
        }
        self.throw_time -= FIXED_DT;
        if self.throw_time <= 0.0 {
            self.running &= !bit(kind);
            self.slow_down(v.position_rate, v.interest_rate);
        }
    }

    /// `vf52`. Returns whether it is over.
    fn back(&mut self, v: &mut EffectView, mob: &Fighter) -> bool {
        let center = mob.camera_bone(BONE_PELVIS);
        let mut interest = center;
        if let Some(target) = target(v.world) {
            let other = target.camera_bone(BONE_CHEST);
            if other.distance_squared(center) < 9.0 {
                interest = (center + other) * 0.5;
            }
        }
        let t = self.back_blend;
        self.back_blend = 0.5;
        let rest = 1.0 - t;
        let height = mob.view_height;
        let size = (rest + 1.0) * t * height + rest * rest * 0.38;
        // 10 degrees up, and to one side.
        let turn = rotation(Vec3::Y, self.back_turn * -std::f32::consts::FRAC_PI_4)
            * rotation(Vec3::X, -10f32.to_radians());
        let dir = turn * mob.facing.normalize_or(Vec3::Z) * size;
        let offset = self.back_spring.step(height * 2.5) + Vec3::Y * 0.4;
        let position = center + dir * (height.clamp(1.0, 1.25) + 1.8) + offset;
        v.go_to(v.previous.position, position);
        v.camera.interest = interest + offset;
        self.back_time -= FIXED_DT;
        let over = self.back_time <= 0.0;
        if over {
            self.running &= !(bit(kind::HIT) | bit(kind::BACK));
        }
        over
    }

    /// `vf55`.
    fn behind(&mut self, v: &mut EffectView, mob: &Fighter) {
        let interest = mob.camera_bone(BONE_PELVIS);
        let position = interest - mob.facing * CLOSE;
        let last = *self.follower.get_or_insert((position, interest));
        if v.blocked(position, interest) {
            self.behind_time = 0.0;
        } else {
            let next = (last.0.lerp(position, 0.02), last.1.lerp(interest, 0.02));
            (v.camera.position, v.camera.interest) = next;
            self.follower = Some(next);
        }
        self.behind_time -= FIXED_DT;
        self.stop_after(kind::BEHIND, self.behind_time);
    }
}

/// The fighter the player is locked on to.
fn target(world: &BattleWorld) -> Option<&Fighter> {
    world.fighters.get(world.player_target()?)
}

fn is_left_of(mob: &Fighter, camera: &CameraPose) -> bool {
    let eye = camera.position - mob.position;
    eye.z * mob.facing.x - mob.facing.z * eye.x < 0.0
}

/// `CameraTrack`: grows to its value.
#[derive(Debug, Clone, Copy, Default)]
struct Track {
    value: f32,
    elapsed: f32,
    duration: f32,
}

impl Track {
    fn get(&self) -> f32 {
        if self.duration > TINY {
            self.elapsed / self.duration * self.value
        } else {
            self.value
        }
    }
}

/// `vf06`-`vf19` and `UpdateTracks`: moves the camera away from its place.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CameraTracks {
    enabled: bool,
    /// Ends the tracks when it runs out; 0 for no end.
    elapsed: f32,
    duration: f32,
    blend_elapsed: f32,
    blend_duration: f32,
    tracks: [Track; 9],
}

impl CameraTracks {
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// `vf18`. `frames` is the time after which they end.
    pub fn start(&mut self, item: &BacCamera, frames: u32) {
        if item.flags & camera_flags::TRACKS == 0 {
            return;
        }
        let seconds = |frames: u16| f32::from(frames) * FIXED_DT;
        *self = Self {
            enabled: true,
            elapsed: 0.0,
            duration: frames as f32 * FIXED_DT,
            blend_elapsed: 0.0,
            blend_duration: seconds(item.blend_frames),
            tracks: std::array::from_fn(|i| {
                let value = item.track_values[i];
                Track {
                    // Distances: along the view, aside and up.
                    value: if matches!(i, 0 | 5 | 6) {
                        value
                    } else {
                        value.to_radians()
                    },
                    elapsed: 0.0,
                    duration: seconds(item.track_frames[i]),
                }
            }),
        };
    }

    /// Returns whether the tracks have ended.
    pub fn update(
        &mut self,
        camera: &mut CameraPose,
        world: &BattleWorld,
        stage: &CameraStage,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        let [
            along,
            yaw,
            pitch,
            orbit_yaw,
            orbit_pitch,
            aside,
            up,
            fov_y,
            roll,
        ] = self.tracks.map(|t| t.get());
        let (mut position, mut interest) = (camera.position, camera.interest);
        let back = (position - interest).normalize_or_zero();
        let side = Vec3::Y.cross(back).normalize_or_zero();
        let turn = |yaw, pitch| -> Quat { rotation(Vec3::Y, yaw) * rotation(side, pitch) };

        position += back * along;
        let distance = interest.distance(position);
        interest = position - turn(yaw, pitch) * back * distance;
        position = interest + turn(orbit_yaw, orbit_pitch) * back * distance;
        let shift = side * aside + Vec3::Y * up;
        position += shift;
        interest += shift;
        camera.fov_y = FREE_FOV_Y.to_radians() + fov_y;
        camera.roll = roll;

        let step = if world
            .fighters
            .get(world.player_index)
            .is_some_and(|f| f.damage.in_hitstop)
        {
            0.0
        } else {
            FIXED_DT
        };
        self.blend_elapsed = (self.blend_elapsed + step).min(self.blend_duration);
        if self.blend_duration > TINY {
            let rate = self.blend_elapsed / self.blend_duration;
            position = camera.position.lerp(position, rate);
            interest = camera.interest.lerp(interest, rate);
            camera.fov_y = FREE_FOV_Y.to_radians() + fov_y * rate;
            camera.roll = roll * rate;
        }
        if (self.blend_elapsed - self.blend_duration).abs() < TINY {
            for t in &mut self.tracks {
                t.elapsed = (t.elapsed + step).min(t.duration);
            }
        }
        self.elapsed += step;
        let mut ended = false;
        if self.duration > TINY {
            let middle = (position + interest) * 0.5;
            ended = stage.blocks(&world.terrain, position, middle) || self.elapsed > self.duration;
        }
        if position == interest {
            ended = true;
            position += Vec3::Z * 1.7;
        }
        camera.position = position;
        camera.interest = interest;
        if ended {
            self.reset();
        }
        ended
    }
}

impl Fighter {
    /// `MobBody::GetBonePosition` for the cameras. Without a skeleton the
    /// bones are guessed from the size of the body.
    pub(crate) fn camera_bone(&self, slot: u16) -> Vec3 {
        if self.mob_action.slot_transform(slot).is_some() {
            return self.slot_world(slot).0;
        }
        let height = match slot {
            BONE_CHEST | BONE_NECK => 1.3,
            BONE_HEAD => 1.5,
            BONE_PELVIS => 1.0,
            _ => 0.0,
        };
        self.feet() + Vec3::Y * (self.view_height * height)
    }

    /// The way a bone points up.
    pub(crate) fn camera_bone_up(&self, slot: u16) -> Vec3 {
        match self.mob_action.slot_transform(slot) {
            Some(_) => (self.slot_world(slot).1 * Vec3::Y).normalize_or(Vec3::Y),
            None => Vec3::Y,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::default_camera::tests::world;

    pub(crate) fn item(kind: u16) -> BacCamera {
        BacCamera {
            hdr: toki_formats::bac::BacItemHeader {
                start_time: 0,
                duration: 10,
                ..Default::default()
            },
            kind,
            bone_link: 0,
            ean_index: 0,
            start_frame: 0,
            raw_10: 0,
            blend_frames: 0,
            track_values: [0.0; 9],
            track_frames: [0; 9],
            flags: 0,
        }
    }

    const POSE: CameraPose = CameraPose {
        position: Vec3::new(0.0, 2.0, -5.0),
        interest: Vec3::new(0.0, 2.0, 0.0),
        fov_y: 0.8,
        roll: 0.0,
    };

    #[test]
    fn side_views_look_past_the_two_at_their_target() {
        let mut side = Side {
            owner: Vec3::new(2.0, 5.0, 0.0),
            partner: Vec3::new(-2.0, 5.0, 0.0),
            target: Some(Vec3::new(0.0, 5.0, 10.0)),
        };
        let close = |a: (Vec3, Vec3), b: (Vec3, Vec3)| {
            assert!(a.0.distance(b.0) < 1e-5 && a.1 == b.1, "{a:?} {b:?}");
        };
        close(
            side.view(),
            (Vec3::new(0.0, 5.0, -4.0), Vec3::new(0.0, 5.0, 10.0)),
        );
        // Too close to tell where it is.
        side.target = Some(Vec3::new(0.0, 5.0, 0.5));
        close(
            side.view(),
            (Vec3::new(0.0, 5.0, 4.0), Vec3::new(0.0, 5.0, 0.5)),
        );
        side.target = None;
        close(
            side.view(),
            (Vec3::new(0.0, 5.0, -4.0), Vec3::new(0.0, 5.0, 0.0)),
        );
    }

    fn tracked(edit: impl FnOnce(&mut BacCamera), frames: usize) -> CameraPose {
        let mut i = item(kind::ABOVE);
        i.flags = camera_flags::TRACKS;
        edit(&mut i);
        let (w, stage) = (world(), CameraStage::default());
        let mut t = CameraTracks::default();
        t.start(&i, 0);
        let mut pose = POSE;
        for _ in 0..frames {
            pose = POSE;
            assert!(!t.update(&mut pose, &w, &stage));
        }
        pose
    }

    #[test]
    fn tracks_move_and_turn_the_view() {
        let near = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-4, "{a} {b}");
        let p = tracked(|i| i.track_values[0] = 2.0, 1);
        near(p.position, Vec3::new(0.0, 2.0, -7.0));
        near(p.interest, POSE.interest);
        // A quarter turn around what it looks at keeps the distance.
        let p = tracked(|i| i.track_values[3] = 90.0, 1);
        near(p.interest, POSE.interest);
        near(p.position, Vec3::new(-5.0, 2.0, 0.0));
        // A turn of the view leaves the camera behind the turned interest, on
        // its old side, as in the game.
        let p = tracked(|i| i.track_values[1] = 90.0, 1);
        near(p.interest, Vec3::new(5.0, 2.0, -5.0));
        near(p.position, Vec3::new(5.0, 2.0, -10.0));
        let p = tracked(|i| i.track_values[8] = 10.0, 1);
        assert!((p.roll - 10f32.to_radians()).abs() < 1e-6);
    }

    #[test]
    fn tracks_grow_over_their_frames_after_the_blend() {
        let up = |blend, frames| {
            tracked(
                |i| {
                    i.track_values[6] = 1.0;
                    i.track_frames[6] = 10;
                    i.blend_frames = blend;
                },
                frames,
            )
            .position
            .y - 2.0
        };
        assert_eq!(up(0, 1), 0.0);
        assert!((up(0, 6) - 0.5).abs() < 1e-3);
        assert!((up(0, 30) - 1.0).abs() < 1e-5);
        assert_eq!(up(20, 15), 0.0);
        assert!((up(20, 60) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn effects_end_and_only_one_shake_runs() {
        let (w, stage) = (world(), CameraStage::default());
        for kind in (0..32).filter(|k| PORTED & bit(*k) != 0) {
            let mut e = CameraEffects::default();
            if [kind::SIDE, kind::SIDE_PAIR].contains(&kind) {
                e.start(kind, 1.0, 0, &w, &POSE, None);
                assert_eq!(e.running, 0, "only in a DUAL ultimate");
                continue;
            }
            let (mut camera, mut previous) = (POSE, POSE);
            e.start(kind::SHAKE_WEAK, 1.0, 0, &w, &camera, None);
            e.start(kind, 10.5 * FIXED_DT, 0, &w, &camera, None);
            if SHAKES & bit(kind) != 0 {
                assert_eq!(e.running, bit(kind));
            }
            e.stop(if kind == 0 { 31 } else { kind::SHAKE_WEAK });
            let mut frames = 0;
            while e.running != 0 {
                camera = POSE;
                e.run(&mut EffectView {
                    world: &w,
                    stage: &stage,
                    camera: &mut camera,
                    previous: &mut previous,
                    position_rate: 0.5,
                    interest_rate: 0.5,
                    moved: false,
                });
                assert!(camera.position.is_finite() && camera.interest.is_finite());
                if kind != kind::FIXED {
                    assert_ne!(camera, POSE, "kind {kind}");
                }
                frames += 1;
                assert!(frames < 20, "kind {kind} does not end");
            }
            assert_eq!(frames, 11, "kind {kind}");
        }
    }
}
