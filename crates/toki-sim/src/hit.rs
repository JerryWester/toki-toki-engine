//! Start of `XG::Game::Battle::Hit`: which hitboxes touch which fighters.
//!
//! Every tick, after the fighters have moved, the live hitbox items (BAC type
//! 0x01) of each fighter's action become world-space shapes and are tested
//! against the other fighters' bodies. What touches ends up in
//! [`crate::BattleWorld::hits`]. [`crate::damage`] works out what the hits do.
//!
//! From the decomp:
//!
//! - which items are live, and their ids, layers and shapes:
//!   `MobAction::vf05` (0x1400f7110) and `BuildHitShape` (0x1400f6510);
//! - of several body parts touched by one hitbox, the one with the highest
//!   priority counts: `Hit::QueueHitResult` (0x140146350);
//! - a hitbox hits the same target again as soon as the invincible time after
//!   the last hit is over, unless it is one that counts only once
//!   (`Hit::ResolveOverlaps`, 0x140146d90, looks at all of them every frame);
//! - which version of the BDM entry applies: `Mob::vf74` (0x1400c8bf0).
//!
//! Read from the exe:
//!
//! - Contact point, hit direction and who may hit whom: 0x140149390.
//! - Which layers meet: the filter table in every stage's `#FMP` file (see
//!   [`layer`]).
//! - The two default body spheres: the initializer at 0x140001bc8.
//! - What counts as from behind: 0x14011fb50.
//!
//! Stand-ins:
//!
//! - **The overlap test** is Havok's in the game. Here the shapes are
//!   intersected directly.
//! - **The body's own shape** is the collision capsule; the game takes the
//!   physics body's shapes (`PhysVarChar`).
//! - **Special bodies.** Three giants have other spheres (`Mob::vf16`), which
//!   are not applied. The sizes of `chara_body_shape.cbs` are.
//!
//! Projectiles ([`crate::shot`]) bring volumes of their own: one kind hits
//! fighters and other shots, the other is what attacks and guards meet.
//!
//! Not modeled: sensor items and items that need a grabbed victim.

use std::sync::Arc;

use glam::{Mat3, Quat, Vec3};
use toki_formats::bac::BacHitbox;
use toki_formats::bdm::{BdmEntry, BdmFile, BdmSubEntry, state_index};
use toki_formats::ean::quat_from_euler;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::{Fighter, Team};
use crate::forms::kind;
use crate::mob_action::Trigger;
use crate::mob_state::MobStateId;
use crate::mob_stats::MobStats;
use crate::pose::{SLOT_BASE, SLOT_PELVIS};
use crate::shot::{ShotBank, ShotVolume, VolumeKind};
use crate::stage_mesh::closest_between_segments;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, math};

/// `BacHitbox::hitbox_flags`.
pub mod item_flags {
    /// Lives only while the attacker holds a grabbed fighter.
    pub const GRABBED: u16 = 0x1;
    /// Hits the attacker's own side.
    pub const OWN_SIDE: u16 = 0x2;
    /// Not an attack: a volume that reports what enters it.
    pub const SENSOR: u16 = 0x8;
    pub const ABSORB_SHOT: u16 = 0x10;
    pub const REFLECT_SHOT: u16 = 0x20;
    /// Follows the lock-on target's body instead of the attacker's.
    pub const ON_TARGET: u16 = 0x80;
    pub const ERASE_SHOT: u16 = 0x100;
    pub const BOUNCE_SHOT: u16 = 0x800;
    pub const COUNTER_SHOT: u16 = 0x1000;
    /// Gone once it has hit anyone.
    pub const ONCE: u16 = 0x2000;
    /// Hits only the attacker.
    pub const SELF_ONLY: u16 = 0x8000;
}

/// `BacHitbox::shape_flags` bit: hits only the fighter locked on to when the
/// item started.
const TRACKS_TARGET: u8 = 0x10;

/// `HitLayer`: collision layers, one per side for each kind. Every `#FMP`
/// stage names them and lists which ones meet. An attack ("Atari") meets the
/// other side's bodies ("Kurai"), attacks and projectiles.
pub mod layer {
    /// `PlayerFriendAtari`.
    pub const ATTACK_ALPHA: u8 = 0x20;
    /// `PlayerFriendKurai`; the decomp calls it a shot layer.
    pub const BODY_ALPHA: u8 = 0x21;
    /// `PlayerRivalAtari`.
    pub const ATTACK_BETA: u8 = 0x22;
    /// `PlayerRivalKurai`.
    pub const BODY_BETA: u8 = 0x23;
    // These meet only projectiles: erase, absorb, reflect, bounce, counter.
    pub const ERASE_SHOT: u8 = 0x2a;
    pub const ABSORB_SHOT: u8 = 0x2c;
    pub const REFLECT_SHOT: u8 = 0x2e;
    pub const BOUNCE_SHOT: u8 = 0x30;
    pub const COUNTER_SHOT: u8 = 0x32;
    /// `FriendShotAtari`: a shot that hits. Beta's (`RivalShotAtari`) is 2 up.
    pub const SHOT_ALPHA: u8 = 0x26;
    pub const SHOT_BETA: u8 = 0x28;
    /// `FriendShotKurai`: the body of a shot. Beta's is 2 up.
    pub const SHOT_BODY_ALPHA: u8 = 0x27;
    pub const SHOT_BODY_BETA: u8 = 0x29;
}

/// Whether a layer is one of the second side.
fn is_rival_layer(layer: u8) -> bool {
    match layer {
        // What hits and what is hit of a side, and the same of its shots,
        // come in pairs.
        layer::ATTACK_ALPHA..=layer::BODY_BETA => layer >= layer::ATTACK_BETA,
        layer::SHOT_ALPHA..=layer::SHOT_BODY_BETA => layer >= layer::SHOT_BETA,
        _ => layer & 1 != 0,
    }
}

/// The same kind of layer on the first or the second side.
fn on_side(layer: u8, is_rival: bool) -> u8 {
    let step = match layer {
        layer::ATTACK_ALPHA..=layer::SHOT_BODY_BETA => 2,
        _ => 1,
    };
    match (is_rival_layer(layer), is_rival) {
        (false, true) => layer + step,
        (true, false) => layer - step,
        _ => layer,
    }
}

/// Whether what two fighters have on these layers meets, by a rule for the
/// layers of two sides. With more than two teams, any two of them are the two
/// sides. A layer of the other side than its owner's aims at the owner's own.
fn sides_meet(a: (u8, Team), b: (u8, Team), rule: impl Fn(u8, u8) -> bool) -> bool {
    let is_turned = |(layer, team): (u8, Team)| is_rival_layer(layer) != team.is_rival();
    rule(on_side(a.0, false), on_side(b.0, true)) && ((a.1 != b.1) ^ is_turned(a) ^ is_turned(b))
}

/// The body layer an attack layer meets.
fn body_layer_hit_by(attack: u8) -> Option<u8> {
    match attack {
        layer::ATTACK_ALPHA | layer::SHOT_ALPHA => Some(layer::BODY_BETA),
        layer::ATTACK_BETA | layer::SHOT_BETA => Some(layer::BODY_ALPHA),
        _ => None,
    }
}

/// Of the layers of shots, the one a fighter's attack or special volume meets.
/// The rows of the stages' filter table are the same for each kind.
fn shot_layer_met_by(attack: u8) -> Option<u8> {
    use layer::*;
    let (alpha, beta) = match attack & !1 {
        ERASE_SHOT | ABSORB_SHOT => (SHOT_BETA, SHOT_ALPHA),
        REFLECT_SHOT | BOUNCE_SHOT | COUNTER_SHOT => (SHOT_BODY_BETA, SHOT_BODY_ALPHA),
        _ => {
            return match attack {
                ATTACK_ALPHA => Some(SHOT_BODY_BETA),
                ATTACK_BETA => Some(SHOT_BODY_ALPHA),
                _ => None,
            };
        }
    };
    Some(if attack & 1 == 0 { alpha } else { beta })
}

/// `Hit::GetAttackLayer`.
fn attack_layer(team: Team) -> u8 {
    match team.is_rival() {
        false => layer::ATTACK_ALPHA,
        true => layer::ATTACK_BETA,
    }
}

/// `Hit::GetShotAttackLayer`, the layer of a fighter's body.
fn body_layer(team: Team) -> u8 {
    match team.is_rival() {
        false => layer::BODY_ALPHA,
        true => layer::BODY_BETA,
    }
}

/// The layer `vf05` gives an item; its tests in the game's order. Grab items
/// never get here.
fn item_layer(item: &BacHitbox, team: Team) -> u8 {
    use item_flags::*;
    let beta = u8::from(team.is_rival());
    let special = [
        (ERASE_SHOT, layer::ERASE_SHOT),
        (ABSORB_SHOT, layer::ABSORB_SHOT),
        (REFLECT_SHOT, layer::REFLECT_SHOT),
        (BOUNCE_SHOT, layer::BOUNCE_SHOT),
        (COUNTER_SHOT, layer::COUNTER_SHOT),
    ];
    if let Some((_, base)) = special.iter().find(|(f, _)| item.hitbox_flags & f != 0) {
        return base + beta;
    }
    if item.hitbox_flags & OWN_SIDE != 0 {
        return on_side(attack_layer(team), !team.is_rival());
    }
    attack_layer(team)
}

/// `BdmBank`: which file a hitbox's BDM entry is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BdmBank {
    Cmn = 0,
    Chara = 1,
    Skill = 2,
    /// The file of the shot that hit ([`HitResult::shot`]).
    Shot = 3,
}

impl BdmBank {
    pub fn from_item(item: &BacHitbox) -> Option<Self> {
        match item.bdm_bank {
            0 => Some(Self::Cmn),
            1 => Some(Self::Chara),
            2 => Some(Self::Skill),
            _ => None,
        }
    }
}

/// A shape in world space (`HitShape`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HitShape {
    /// A sphere, when `a == b`, or a capsule.
    /// `center` is what `a` and `b` are measured from.
    Capsule {
        center: Vec3,
        a: Vec3,
        b: Vec3,
        radius: f32,
    },
    /// Half sizes along the columns of `axes`.
    Box {
        center: Vec3,
        half: Vec3,
        axes: Mat3,
    },
}

impl HitShape {
    /// `BuildHitShape`: `item` attached at `origin` with the bone's axes
    /// (and scale) in `bone`. `lift` raises the offset along the bone's Y.
    /// `scale` is that of the fighter's size.
    /// A box turns with the fighter (`body`), not with the bone.
    fn from_item(
        item: &BacHitbox,
        origin: Vec3,
        bone: Mat3,
        body: Mat3,
        lift: f32,
        scale: f32,
    ) -> Self {
        let mut p = item.params;
        p[1] += lift;
        // All but the angles of a box are lengths.
        let is_box = matches!(item.shape_flags & 0xf, 2 | 5);
        for length in &mut p[..if is_box { 6 } else { 10 }] {
            *length *= scale;
        }
        let center = origin + bone * Vec3::new(p[0], p[1], p[2]);
        match item.shape_flags & 0xf {
            1 | 4 => Self::Capsule {
                center,
                // Two ends relative to the centre. `Hit::BuildShape` stores
                // Havok's capsules the same way, with one end at zero.
                a: center + bone * Vec3::new(p[4], p[5], p[6]),
                b: center + bone * Vec3::new(p[7], p[8], p[9]),
                radius: p[3],
            },
            2 | 5 => Self::Box {
                center,
                half: Vec3::new(p[3], p[4], p[5]),
                axes: body * Mat3::from_quat(Quat::from_array(quat_from_euler(p[6], p[7], p[8]))),
            },
            // The game leaves kinds above 5 as an empty sphere at the centre.
            kind => Self::Capsule {
                center,
                a: center,
                b: center,
                radius: if matches!(kind, 0 | 3) { p[3] } else { 0.0 },
            },
        }
    }

    /// Whether the shape touches the body part `p`, and if so where the game
    /// puts the contact point (0x140149390).
    pub fn touches(&self, p: &BodyPart) -> Option<Vec3> {
        let (on_axis, on_shape, reach) = match *self {
            Self::Capsule { a, b, radius, .. } => {
                let (on_axis, on_shape) = closest_between_segments(p.a, p.b, a, b);
                (on_axis, on_shape, radius)
            }
            Self::Box { center, half, axes } => {
                let (on_axis, on_shape) = closest_to_box(p.a, p.b, center, half, axes);
                (on_axis, on_shape, 0.0)
            }
        };
        // Written so that a NaN from bad data is a miss.
        let touches = on_axis.distance(on_shape) <= p.radius + reach;
        touches.then(|| self.contact_point(p, on_axis))
    }

    fn contact_point(&self, p: &BodyPart, on_axis: Vec3) -> Vec3 {
        let center = self.center();
        // The point of the part's surface towards the hitbox's centre.
        let surface = |from: Vec3| from + (center - from).normalize_or_zero() * p.radius;
        if p.a == p.b {
            return surface(p.a);
        }
        match *self {
            Self::Capsule { a, b, .. } if a == b => surface(on_axis),
            Self::Capsule { .. } => on_axis,
            Self::Box { .. } => {
                let middle = (p.a + p.b) * 0.5;
                let axis = (p.b - p.a).normalize_or_zero();
                (middle + axis * axis.dot(center - middle) + center) * 0.5
            }
        }
    }

    /// Where the game says that two shots of any shape met, seen from this one
    /// (0x140149390). For long shapes it is a rough guess: the ends of a
    /// capsule are measured from its centre, which for a beam is its head.
    pub(crate) fn met_at(&self, other: &Self) -> Vec3 {
        let center = self.center();
        let dist = other.center() - center;
        match *self {
            Self::Capsule { a, b, radius, .. } if a == b => {
                center + dist.normalize_or_zero() * radius
            }
            Self::Capsule { a, b, radius, .. } => {
                let axis = a - b;
                match *other {
                    Self::Capsule { a: oa, b: ob, .. } if oa == ob => {
                        let half = axis.length() * 0.5;
                        let way = axis.normalize_or_zero();
                        let on_axis = center + way * way.dot(dist).clamp(-half, half);
                        on_axis + (oa - on_axis).normalize_or_zero() * radius
                    }
                    Self::Capsule { a: oa, b: ob, .. } => {
                        let other_axis = oa - ob;
                        let normal = axis.cross(other_axis);
                        if normal == Vec3::ZERO {
                            return center;
                        }
                        // Where the two lines are closest.
                        let t = dist.cross(other_axis).dot(normal) / normal.length_squared();
                        let length = axis.length();
                        let (low, high) = (-dist.length() / length, (a - center).length() / length);
                        center + axis * if t < low { low } else { t.min(high) }
                    }
                    Self::Box { .. } => {
                        let way = axis.normalize_or_zero();
                        (center + way * way.dot(dist) + other.center()) * 0.5
                    }
                }
            }
            Self::Box { half, axes, .. } => {
                let extent = (axes * half).abs();
                center + dist.clamp(-extent, extent)
            }
        }
    }

    /// The point the shape is built around.
    pub fn center(&self) -> Vec3 {
        match *self {
            Self::Capsule { center, .. } | Self::Box { center, .. } => center,
        }
    }
}

/// Closest points of the segment `p`..`q` and a solid box.
fn closest_to_box(p: Vec3, q: Vec3, center: Vec3, half: Vec3, axes: Mat3) -> (Vec3, Vec3) {
    let to_box = axes.transpose();
    let (p, q) = (to_box * (p - center), to_box * (q - center));
    let (half, d) = (half.abs(), q - p);
    let nearest = |t: f32| {
        let on = p + d * t;
        (on, on.clamp(-half, half))
    };
    // The squared distance is convex in `t`, so its slope changes sign once.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        let (on, clamped) = nearest(mid);
        let slope = d.dot(on - clamped);
        if slope > 0.0 {
            hi = mid;
        } else if slope < 0.0 {
            lo = mid;
        } else {
            (lo, hi) = (mid, mid);
            break;
        }
    }
    // The bisection only approaches the ends.
    let gap = |t: f32| {
        let (on, clamped) = nearest(t);
        on.distance_squared(clamped)
    };
    let mut t = (lo + hi) * 0.5;
    for end in [0.0, 1.0] {
        if gap(end) < gap(t) {
            t = end;
        }
    }
    let (on, clamped) = nearest(t);
    (center + axes * on, center + axes * clamped)
}

/// A live hitbox (`HitAttackVolume`), for one tick.
#[derive(Debug, Clone, Copy)]
pub struct AttackVolume {
    pub shape: HitShape,
    /// Index of the attacker in [`BattleWorld::fighters`].
    pub owner: usize,
    /// Index of the BAC item in its entry.
    pub item: u16,
    pub hit_id: u32,
    pub layer: u8,
    /// The only fighter it can hit, or -1 for anyone.
    pub only_target: i16,
    pub flags: u16,
    pub bank: BdmBank,
    pub bdm_entry_id: u16,
    pub skill_slot: i32,
    pub damage_bac: u16,
    pub guard_damage_bac: u16,
    pub ki_bac: u16,
    /// Shots up to this strength are erased or absorbed.
    pub power: i16,
}

/// `m_targetMobSlotDA` for a tracking item that started without a target.
pub(crate) const NO_TARGET: i16 = 0xe;

/// One fighter hit by one hitbox this tick (`HitResultEntry`).
#[derive(Debug, Clone, PartialEq)]
pub struct HitResult {
    /// Indices in [`BattleWorld::fighters`].
    pub attacker: usize,
    /// A hit without an attacker, from the fighter's own Super Soul. It cannot
    /// be blocked or avoided, and `attacker` is the victim.
    pub by_itself: bool,
    pub victim: usize,
    pub hit_id: u32,
    /// Index of the hitbox item in the attacker's BAC entry, or of the hit in
    /// the shot's entry.
    pub item: u16,
    /// Of the body part hit: 1 for the head, 0 for the rest.
    pub priority: i32,
    pub attacker_layer: u8,
    pub victim_layer: u8,
    /// `BacHitbox::hitbox_flags`; 0 for a shot.
    pub flags: u16,
    /// Where the two touch.
    pub point: Vec3,
    /// Unit direction from the attacker to the victim.
    pub direction: Vec3,
    /// Centre of the hitbox (`HitResultEntry::m_attackPos20`): what its capsule is measured from.
    pub origin: Vec3,
    pub bank: BdmBank,
    pub bdm_entry_id: u16,
    /// Skill slot of the attacker's action, or -1.
    pub skill_slot: i32,
    /// Which version of the BDM entry applies ([`state_index`]).
    pub bdm_state: u8,
    /// `BacHitbox::damage()` (`MobHitRecord::m_damage88`).
    pub damage_bac: u16,
    /// `BacHitbox::guard_damage()` (`MobHitRecord::m_guardDamage8a`).
    pub guard_damage_bac: u16,
    /// `BacHitbox::ki_damage()` (`MobHitRecord::m_ki8c`).
    pub ki_bac: u16,
    /// What Super Souls ask for.
    pub special: Option<SpecialHit>,
    /// The shot that hit, if one did.
    pub shot: Option<ShotHit>,
}

/// Hits that Super Souls ask for (0x140064490).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SpecialHit {
    ChargedKiBlast = 1,
    /// The blow that breaks the guard.
    HeavySmash,
    ChargedAttack,
}

/// What a hit needs to know of its shot, which may be gone by then.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotHit {
    pub id: u32,
    pub bank: Arc<ShotBank>,
    /// Attack value of its fighter when it started.
    pub attack: f32,
    /// `BsaHit::power` of the item that hit.
    pub power: i16,
}

impl HitResult {
    /// From a basic attack or a ki blast, not from another skill.
    pub(crate) fn is_basic(&self) -> bool {
        !(0..=6).contains(&self.skill_slot) && self.skill_slot != 8
    }
}

/// One volume of a fighter's body: a capsule, or a sphere if `a == b`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyPart {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    /// Of the parts one hitbox touches, the highest counts.
    pub priority: i32,
}

/// The default `MobBodySphere`s: bone slot, offset in the bone's axes, radius
/// and priority.
const BODY_SPHERES: [(u16, Vec3, f32, i32); 2] = [
    // Pelvis.
    (4, Vec3::new(0.0, -0.2, 0.0), 0.5, 0),
    // Head.
    (2, Vec3::ZERO, 0.2, 1),
];

/// `Mob::vf68`: what of a fighter can be hit.
fn body_parts(f: &Fighter) -> Vec<BodyPart> {
    let (a, b) = f.body.axis(f.feet());
    let mut parts = vec![BodyPart {
        a,
        b,
        radius: f.body.radius,
        priority: 0,
    }];
    let factors = [f.shape.pelvis, f.shape.head];
    for ((slot, offset, radius, priority), factor) in BODY_SPHERES.into_iter().zip(factors) {
        if f.mob_action.slot_transform(slot).is_some() {
            let (at, axes) = f.slot_world(slot);
            let center = at + axes * offset;
            parts.push(BodyPart {
                a: center,
                b: center,
                radius: radius * factor,
                priority,
            });
        }
    }
    parts
}

/// Of the parts that a shape touches, the priority and contact point of the one
/// that counts. `Hit::QueueHitResult` keeps the first of equal priorities.
fn touched_part(shape: &HitShape, f: &Fighter) -> Option<(i32, Vec3)> {
    let mut found: Option<(i32, Vec3)> = None;
    for part in body_parts(f) {
        if found.is_none_or(|(best, _)| best < part.priority)
            && let Some(point) = shape.touches(&part)
        {
            found = Some((part.priority, point));
        }
    }
    found
}

fn ignores_guard(entry: &BdmEntry) -> bool {
    entry.sub_entries[0].flags & toki_formats::bdm::hit_flags::IGNORE_GUARD_STATUS != 0
}

/// Cosine past which a hit comes from behind (0x14148a26c, 105 degrees off
/// the front).
pub(crate) const FROM_BEHIND: f32 = 0.258_819;

/// `Mob::vf74` (`0x1400c8bf0`): picks which of the ten BDM sub-entry versions
/// applies based on the victim's current state, posture, and hit direction.
fn bdm_state(victim: &Fighter, direction: Vec3, ignore_guard_status: bool) -> usize {
    match pose_state(victim, direction, ignore_guard_status) {
        // `Mob::vf75`.
        state if state != state_index::FROM_BEHIND && victim.guards_by_itself() => {
            state_index::GUARD
        }
        state => state,
    }
}

fn pose_state(victim: &Fighter, direction: Vec3, ignore_guard_status: bool) -> usize {
    let flat = Vec3::new(direction.x, 0.0, direction.z).normalize_or_zero();
    let from_behind = flat.dot(victim.facing) > FROM_BEHIND;
    match victim.armor() {
        Some(0x0D) => return state_index::GUARD,
        Some(5 | 0x15) if !ignore_guard_status => return state_index::GUARD,
        _ => {}
    }
    match victim.state.id {
        MobStateId::Bound => state_index::BOUND,
        MobStateId::Down => state_index::DOWN,
        MobStateId::Taiyou
        | MobStateId::ShockDamage
        | MobStateId::ParalysisDamage
        | MobStateId::StopDamage
        | MobStateId::TimeStopDamage => state_index::DISABLED,
        state if state.is_stagger_state() => state_index::DISABLED,
        MobStateId::DamageAir
        | MobStateId::BlowDown
        | MobStateId::SpinDown
        | MobStateId::FloatDown
        | MobStateId::DualStarterDamage => {
            if matches!(victim.damage.last_bdm_type, 6 | 0x15) {
                state_index::KNOCKED_AWAY_TYPE_6
            } else {
                state_index::KNOCKED_AWAY
            }
        }
        MobStateId::Guard | MobStateId::DamageGuard if !from_behind => state_index::GUARD,
        MobStateId::Skill => {
            if from_behind {
                state_index::SKILL_FROM_BEHIND
            } else {
                state_index::SKILL
            }
        }
        _ => {
            if from_behind {
                state_index::FROM_BEHIND
            } else {
                state_index::DEFAULT
            }
        }
    }
}

impl Fighter {
    /// Whether this hitbox of the fighter's action can hit anyone now.
    fn can_hit_with(&self, item: &BacHitbox) -> bool {
        item.hitbox_flags & item_flags::SENSOR == 0
            && (item.hitbox_flags & item_flags::GRABBED == 0
                || self.state.id == MobStateId::LockSkill)
    }

    /// Whether the action has a hitbox out in this tick, for the frame data of
    /// training mode. Also counts one that has hit already.
    pub fn has_hitbox_out(&self) -> bool {
        let items = self.mob_action.entry().map_or(&[][..], |e| e.hitboxes());
        items.iter().any(|item| {
            let trigger = self.mob_action.trigger(&item.hdr);
            self.can_hit_with(item) && !matches!(trigger, Trigger::Inactive | Trigger::Exit)
        })
    }

    /// How large the hitbox `item` is, and the factor of `BuildHitShape` for
    /// how far it is lifted.
    fn hit_scale(&self, item: &BacHitbox) -> (f32, f32) {
        // The table has no row for the body of the Giant Form.
        let is_giant = self.form().is_some_and(|f| f.kind() == kind::GIANT);
        if is_giant || matches!(item.shape_flags & 0xf, 3..=5) {
            return (1.0, 1.0);
        }
        let shape = &self.shape;
        let scale = if self.mob_action.plays_shared_clip() {
            shape.shared_hits
        } else if self.mob_action.active_skill_slot() >= 0 {
            shape.skill_hits
        } else {
            shape.own_hits
        };
        (scale, 2.0 - shape.shared_hits)
    }

    /// The ground point the body stands on (`b_C_Base`).
    pub fn feet(&self) -> Vec3 {
        self.position - Vec3::Y * FIGHTER_HALF_HEIGHT
    }

    /// `Mob::GetCenterPos` (0x1400c8550): the point that attacks lead to and turn from. How high
    /// it is differs from character to character.
    pub fn middle(&self) -> Vec3 {
        self.position + Vec3::Y * (self.center_height - FIGHTER_HALF_HEIGHT)
    }

    /// How far the body is tilted, which is not always where it points.
    pub fn body_pitch(&self) -> f32 {
        if self.level { 0.0 } else { self.pitch }
    }

    /// How much higher than its feet the body is drawn, with all its bones
    /// (`Chara::CalcBodyHeight`, 0x140287300). Shared clips place the pelvis
    /// for a body of the usual size, so a taller one would sink into the ground
    /// and a smaller one float.
    pub fn raise(&self) -> f32 {
        (self.reach - 1.0) * self.mob_action.pelvis_height()
    }

    /// The body's axes in the world: yaw and pitch included (`sub_140096150`).
    pub(crate) fn orientation(&self) -> Mat3 {
        Mat3::from_cols(
            self.body_to_world(Vec3::X),
            self.body_to_world(Vec3::Y),
            self.body_to_world(Vec3::Z),
        )
    }

    /// World position and axes of the bone in `slot`; the fighter's own if
    /// there is no such bone. The body stands on its feet, turned and leaning,
    /// and tilts about its pelvis, as it is drawn.
    pub(crate) fn slot_world(&self, slot: u16) -> (Vec3, Mat3) {
        match self
            .mob_action
            .tilted_slot_transform(slot, self.body_pitch())
        {
            Some(t) => {
                let right = self.facing.cross(Vec3::Y);
                let stand = Mat3::from_cols(right, Vec3::Y, -self.facing)
                    * Mat3::from_quat(math::axis_angle(Vec3::Z, self.lean));
                let bone = Mat3::from_quat(t.rot_quat().normalize());
                (
                    self.feet() + Vec3::Y * self.raise() + stand * t.pos_vec3(),
                    stand * bone * Mat3::from_diagonal(t.scale_vec3()),
                )
            }
            None => (self.feet(), self.orientation()),
        }
    }
}

impl BattleWorld {
    /// The fighter that `index` is locked on to.
    pub fn lock_target_of(&self, index: usize) -> Option<usize> {
        let target = self.fighters.get(index)?.lock_on?;
        (target < self.fighters.len()).then_some(target)
    }

    /// The fighter that the one at `player_index` is locked on to.
    pub fn player_target(&self) -> Option<usize> {
        self.lock_target_of(self.player_index)
    }

    /// `Hit::AllocHitId` (0x140147230).
    pub(crate) fn alloc_hit_id(last: &mut u32) -> u32 {
        *last = last.wrapping_add(1);
        if *last == u32::MAX {
            *last = FIRST_HIT_ID;
        }
        *last
    }

    /// `MobAction::vf05` for one fighter: this tick's attack volumes. There are none during
    /// hitstop (`Mob::vf69`, 0x1400d4be0), or a hit that leaves no invincible time would renew
    /// its own hitstop for ever.
    fn attack_volumes(&mut self, owner: usize) -> Vec<AttackVolume> {
        let target = self.lock_target_of(owner);
        let mut out = Vec::new();
        let f = &self.fighters[owner];
        if f.state.id.is_frozen() || f.damage.in_hitstop || f.damage.cancel_locked || f.is_away() {
            return out;
        }
        // The game does not switch back to the attacker's body for the items
        // after one that sits on the target.
        let mut body = owner;
        for (index, item) in self.fighters[owner].mob_action.active_hitboxes() {
            let mut stands = owner;
            if item.hitbox_flags & item_flags::ON_TARGET != 0
                && let Some(t) = target
            {
                (body, stands) = (t, t);
            }
            if !self.fighters[owner].can_hit_with(&item) {
                continue;
            }
            let f = &self.fighters[owner];
            let (origin, bone, lift) = if item.bone_index == SLOT_BASE {
                let turn = self.fighters[stands].orientation();
                let (feet, _) = self.fighters[body].slot_world(SLOT_BASE);
                let (pelvis, _) = self.fighters[body].slot_world(SLOT_PELVIS);
                // A pitched body swings about its pelvis, and the hitbox with it. The game
                // turns a way that is already in world space, so where a clip has the pelvis
                // ahead of the feet, the yaw counts twice.
                let base = pelvis + turn * (feet - pelvis);
                // Undoes the clip's own vertical motion of the base bone, but
                // not for created characters and TG4.
                let bac = f.mob_action.bac();
                let lift = (f.mob_action.slot_transform(SLOT_BASE))
                    .filter(|_| bac.created.is_none() && bac.chara_code != "TG4")
                    .map_or(0.0, |t| -(t.pos_vec3().y + f.raise()));
                (base, turn, lift)
            } else {
                let (at, axes) = self.fighters[body].slot_world(item.bone_index);
                (at, axes, 0.0)
            };
            let (scale, lifted) = f.hit_scale(&item);
            let lift = lift * lifted;
            let shape = HitShape::from_item(&item, origin, bone, f.orientation(), lift, scale);
            let layer = item_layer(&item, f.team);

            let skill_slot = f.mob_action.active_skill_slot();
            // As in the game, an item without its BDM file ends the loop.
            let Some(bank) = BdmBank::from_item(&item) else {
                break;
            };
            if f.mob_action.active_bac().bdm(bank, skill_slot).is_none() {
                break;
            }

            let action = &mut self.fighters[owner].mob_action;
            let plain = layer_is_plain(&item);
            let only_target = if plain && item.shape_flags & TRACKS_TARGET != 0 {
                action.lock_target_slot(index, target.map_or(NO_TARGET, |t| t as i16))
            } else {
                -1
            };
            let last = &mut self.last_hit_id;
            out.push(AttackVolume {
                shape,
                owner,
                item: index,
                hit_id: action.hit_id(index, || Self::alloc_hit_id(last)),
                layer,
                only_target,
                flags: item.hitbox_flags,
                bank,
                bdm_entry_id: item.bdm_entry_id,
                skill_slot,
                damage_bac: item.damage(),
                guard_damage_bac: item.guard_damage(),
                ki_bac: item.ki_damage(),
                power: item.unk14 as i16,
            });
        }
        out
    }

    /// Finds this tick's hits, from the fighters' positions after they moved.
    pub(crate) fn update_hits(&mut self, shot_volumes: &[ShotVolume]) {
        self.hits.clear();
        if self.is_in_scene() {
            return;
        }
        let volumes: Vec<AttackVolume> = (0..self.fighters.len())
            .flat_map(|i| self.attack_volumes(i))
            .collect();
        for v in &volumes {
            for victim in 0..self.fighters.len() {
                if let Some(hit) = self.test(v, victim) {
                    self.fighters[v.owner].mob_action.on_hitbox_hit(v.item);
                    self.hits.push(hit);
                }
            }
        }
        for v in shot_volumes {
            self.shot_meets_bodies(v);
        }
        for (i, a) in shot_volumes.iter().enumerate() {
            for b in &shot_volumes[i + 1..] {
                self.shots_meet(a, b);
            }
        }
        for v in &volumes {
            for s in shot_volumes {
                self.action_meets_shot(v, s);
            }
        }
        for victim in 0..self.fighters.len() {
            self.hit_by_itself(victim);
        }
    }

    /// The hit that a Super Soul has its owner take (0x140063400).
    fn hit_by_itself(&mut self, victim: usize) {
        let f = &mut self.fighters[victim];
        let Some(entry) = f.take_own_hit().filter(|_| !f.stats.ko) else {
            return;
        };
        let point = f.position + Vec3::Y * 0.5;
        let bdm_state = match pose_state(f, Vec3::Y, true) {
            state_index::GUARD => state_index::DEFAULT,
            state => state,
        };
        let team = f.team;
        self.hits.push(HitResult {
            attacker: victim,
            by_itself: true,
            victim,
            hit_id: Self::alloc_hit_id(&mut self.last_hit_id),
            item: 0,
            priority: -1,
            attacker_layer: layer::BODY_BETA,
            victim_layer: body_layer(team),
            flags: 0,
            point,
            direction: Vec3::Y,
            origin: point,
            bank: BdmBank::Cmn,
            bdm_entry_id: entry as u16,
            skill_slot: -1,
            bdm_state: bdm_state as u8,
            damage_bac: 0,
            guard_damage_bac: 0,
            ki_bac: 0,
            special: None,
            shot: None,
        });
    }

    /// Whether something of `owner` on this layer can hit a fighter.
    fn meets_body(&self, layer: u8, owner: usize, victim: usize) -> bool {
        let team = self.fighters[victim].team;
        let owner = (layer, self.fighters[owner].team);
        sides_meet(owner, (body_layer(team), team), |attack, body| {
            body_layer_hit_by(attack) == Some(body)
        })
    }

    /// The hits of a shot's volume on fighters, and what they do to the shot.
    fn shot_meets_bodies(&mut self, v: &ShotVolume) {
        for victim in 0..self.fighters.len() {
            let f = &self.fighters[victim];
            if victim == v.owner || f.is_away() || !self.meets_body(v.layer, v.owner, victim) {
                continue;
            }
            let (item, touched, invincible) = match v.kind {
                VolumeKind::HitAll(item) => (item, Some((-1, f.position)), false),
                VolumeKind::Hit {
                    item,
                    shape,
                    only_target,
                } if only_target.is_none_or(|t| t as usize == victim) => {
                    (item, touched_part(&shape, f), f.is_invincible())
                }
                _ => continue,
            };
            let Some((priority, point)) = touched else {
                continue;
            };
            let shot = &self.shots[v.shot];
            let direction = (f.position - self.fighters[v.owner].position).normalize_or_zero();
            let id = shot.damage_id(&item);
            let entry = shot.bank.bdm.as_ref().and_then(|b| b.find(id));
            if let Some(entry) = entry
                && !invincible
            {
                self.hits.push(HitResult {
                    attacker: v.owner,
                    by_itself: false,
                    victim,
                    hit_id: v.hit_id,
                    item: v.item as u16,
                    priority,
                    attacker_layer: v.layer,
                    victim_layer: body_layer(f.team),
                    flags: 0,
                    point,
                    direction,
                    origin: match v.kind {
                        VolumeKind::Hit { shape, .. } => shape.center(),
                        _ => shot.position,
                    },
                    bank: BdmBank::Shot,
                    bdm_entry_id: id as u16,
                    skill_slot: shot.skill_slot,
                    special: shot.is_charged.then_some(SpecialHit::ChargedKiBlast),
                    bdm_state: bdm_state(f, direction, ignores_guard(entry)) as u8,
                    damage_bac: 0,
                    guard_damage_bac: 0,
                    ki_bac: 0,
                    shot: Some(ShotHit {
                        id: shot.id,
                        bank: Arc::clone(&shot.bank),
                        attack: shot.attack,
                        power: item.power,
                    }),
                });
            }
            let shot = &mut self.shots[v.shot];
            if matches!(v.kind, VolumeKind::HitAll(_)) {
                shot.mark_attribute(&item);
            } else {
                let side = bdm_state(f, direction, false);
                shot.on_body(&item, f, side, point);
            }
        }
    }

    /// Two shots of different sides that touch.
    fn shots_meet(&mut self, a: &ShotVolume, b: &ShotVolume) {
        let (
            VolumeKind::Hit {
                item: item_a,
                shape: shape_a,
                only_target: target_a,
            },
            VolumeKind::Hit {
                item: item_b,
                shape: shape_b,
                only_target: target_b,
            },
        ) = (a.kind, b.kind)
        else {
            return;
        };
        let side = |v: &ShotVolume| (v.layer, self.fighters[v.owner].team);
        let sides = (side(a), side(b));
        let can_hit =
            |target: Option<i16>, owner: usize| target.is_none_or(|t| t as usize == owner);
        let are_hits = |a, b| (a, b) == (layer::SHOT_ALPHA, layer::SHOT_BETA);
        if !sides_meet(sides.0, sides.1, are_hits)
            || a.owner == b.owner
            || !can_hit(target_a, b.owner)
            || !can_hit(target_b, a.owner)
        {
            return;
        }
        if shape_a.touches(&shape_b.as_part()).is_none() {
            return;
        }
        let (on_a, on_b) = (shape_a.met_at(&shape_b), shape_b.met_at(&shape_a));
        let (was_a, was_b) = (&self.shots[a.shot], &self.shots[b.shot]);
        if was_a.is_over() || was_b.is_over() {
            return;
        }
        let (from_a, from_b) = (was_a.clash_damage(&item_a), was_b.clash_damage(&item_b));
        let deflected = was_a.is_deflected() || was_b.is_deflected();
        self.shots[a.shot].on_shot(&item_a, &item_b, deflected, from_b, on_a);
        self.shots[b.shot].on_shot(&item_b, &item_a, deflected, from_a, on_b);
    }

    /// An attack, guard or other volume of an action that touches a shot.
    fn action_meets_shot(&mut self, v: &AttackVolume, s: &ShotVolume) {
        if v.owner == s.owner
            || !sides_meet(
                (v.layer, self.fighters[v.owner].team),
                (s.layer, self.fighters[s.owner].team),
                |v, s| shot_layer_met_by(v) == Some(s),
            )
            || self.shots[s.shot].is_over()
        {
            return;
        }
        let shape = match s.kind {
            VolumeKind::Hit { shape, .. } | VolumeKind::Clash { shape, .. } => shape,
            VolumeKind::HitAll(_) => return,
        };
        let Some(point) = v.shape.touches(&shape.as_part()) else {
            return;
        };
        match s.kind {
            VolumeKind::Clash { item, .. } => {
                let damage = self.damage_to_shot(v);
                self.clash_with_action(s.shot, &item, v.owner, v.layer, damage, point);
            }
            VolumeKind::Hit { item, .. } => {
                let shot = &mut self.shots[s.shot];
                if v.layer & !1 == layer::ERASE_SHOT {
                    shot.on_eraser(&item, v.power);
                } else if let Some(ki) = shot.on_absorber(&item, v.power) {
                    let f = &mut self.fighters[v.owner];
                    MobStats::add_ki(&mut f.ki, f.max_ki, ki);
                }
            }
            VolumeKind::HitAll(_) => {}
        }
    }

    /// What an attack takes from the strength of a shot (`Shot::Actor::vf25`).
    fn damage_to_shot(&self, v: &AttackVolume) -> f32 {
        let f = &self.fighters[v.owner];
        let bdm = f.mob_action.active_bac().bdm(v.bank, v.skill_slot);
        bdm.and_then(|b| b.find(i32::from(v.bdm_entry_id)))
            .map_or(0.0, |e| {
                let raw = f32::from(e.sub_entries[0].damage_amount) + f32::from(v.damage_bac);
                raw * f.blow_attack(v.skill_slot) * 0.01
            })
    }

    fn test(&self, v: &AttackVolume, victim: usize) -> Option<HitResult> {
        let (attacker, f) = (&self.fighters[v.owner], &self.fighters[victim]);
        // Nothing else keeps a hitbox from hitting again.
        if f.is_invincible() || f.is_away() {
            return None;
        }
        let victim_layer = body_layer(f.team);
        let self_only = v.flags & item_flags::SELF_ONLY != 0;
        if !self.meets_body(v.layer, v.owner, victim)
            || (victim == v.owner) != self_only
            || (v.only_target >= 0 && v.only_target as usize != victim)
        {
            return None;
        }
        let (priority, point) = touched_part(&v.shape, f)?;
        // An id the file does not have is no hit (`Mob::vf73`).
        let bdm = attacker.mob_action.bac().bdm(v.bank, v.skill_slot)?;
        let entry = bdm.find(v.bdm_entry_id as i32)?;
        let direction = (f.position - attacker.position).normalize_or_zero();
        Some(HitResult {
            attacker: v.owner,
            by_itself: false,
            victim,
            hit_id: v.hit_id,
            item: v.item,
            priority,
            attacker_layer: v.layer,
            victim_layer,
            flags: v.flags,
            point,
            direction,
            origin: v.shape.center(),
            bank: v.bank,
            bdm_entry_id: v.bdm_entry_id,
            skill_slot: v.skill_slot,
            special: self.fighters[v.owner].special_blow(),
            bdm_state: bdm_state(f, direction, ignores_guard(entry)) as u8,
            damage_bac: v.damage_bac,
            guard_damage_bac: v.guard_damage_bac,
            ki_bac: v.ki_bac,
            shot: None,
        })
    }

    /// The BDM file of a hit (`Hit::ResolveBdmFile`), from the files that the
    /// attacker's action uses.
    pub fn hit_bdm<'a>(&'a self, hit: &'a HitResult) -> Option<&'a BdmFile> {
        match &hit.shot {
            Some(shot) => shot.bank.bdm.as_ref(),
            None => self
                .fighters
                .get(hit.attacker)?
                .mob_action
                .active_bac()
                .bdm(hit.bank, hit.skill_slot),
        }
    }

    /// The BDM entry behind a hit, while the attacker keeps its files.
    pub fn hit_entry<'a>(&'a self, hit: &'a HitResult) -> Option<&'a BdmEntry> {
        self.hit_bdm(hit)?.find(hit.bdm_entry_id as i32)
    }

    /// The version of the BDM entry that applies to the victim.
    pub fn hit_damage<'a>(&'a self, hit: &'a HitResult) -> Option<&'a BdmSubEntry> {
        self.hit_entry(hit)?.sub_entries.get(hit.bdm_state as usize)
    }
}

/// Whether an item is on the attacker's plain attack layer, the only case
/// where the game looks at its tracking bit.
fn layer_is_plain(item: &BacHitbox) -> bool {
    use item_flags::*;
    item.hitbox_flags
        & (OWN_SIDE | ERASE_SHOT | ABSORB_SHOT | REFLECT_SHOT | BOUNCE_SHOT | COUNTER_SHOT)
        == 0
}

/// Where `Hit::AllocHitId` starts counting; lower ids are bodies'.
pub const FIRST_HIT_ID: u32 = 0x1_0000;

impl Checksum for HitResult {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            attacker,
            by_itself,
            victim,
            hit_id,
            item,
            priority,
            attacker_layer,
            victim_layer,
            flags,
            point,
            direction,
            origin,
            bank,
            bdm_entry_id,
            skill_slot,
            bdm_state,
            damage_bac,
            guard_damage_bac,
            ki_bac,
            special,
            shot,
        } = self;
        attacker.checksum(h);
        if *by_itself {
            by_itself.checksum(h);
        }
        victim.checksum(h);
        hit_id.checksum(h);
        item.checksum(h);
        priority.checksum(h);
        attacker_layer.checksum(h);
        victim_layer.checksum(h);
        flags.checksum(h);
        point.checksum(h);
        direction.checksum(h);
        origin.checksum(h);
        (*bank as u8).checksum(h);
        bdm_entry_id.checksum(h);
        skill_slot.checksum(h);
        bdm_state.checksum(h);
        damage_bac.checksum(h);
        guard_damage_bac.checksum(h);
        ki_bac.checksum(h);
        special.map_or(0, |s| s as u32).checksum(h);
        shot.as_ref().map(|s| s.id).checksum(h);
        if let Some(ShotHit {
            id: _,
            bank,
            attack,
            power,
        }) = shot
        {
            bank.checksum(h);
            attack.checksum(h);
            power.checksum(h);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use toki_formats::bac::{BacFile, BacTypeItems};

    use super::*;
    use crate::PlayerInput;
    use crate::mob_action::BacSet;
    use crate::scenario::{DEMO_HITBOX_FRAMES, demo_bac, demo_bac_set};

    fn hitbox(bac: &mut BacFile, action: usize) -> &mut BacHitbox {
        bac.entries[action]
            .types
            .iter_mut()
            .find_map(|t| match t {
                BacTypeItems::Hitbox(items) => Some(&mut items[0]),
                _ => None,
            })
            .unwrap()
    }

    fn set_with(edit: impl FnOnce(&mut BacFile)) -> BacSet {
        let mut set = demo_bac_set();
        let mut bac = demo_bac();
        edit(&mut bac);
        set.slots[crate::mob_action::slot::CHARA] = Some(bac);
        set
    }

    /// Two fighters on the ground, `gap` apart, the player facing the rival.
    fn duel(gap: f32, set: BacSet) -> BattleWorld {
        let mut w = BattleWorld::new_training_arena();
        let set = Arc::new(set);
        for (i, f) in w.fighters.iter_mut().enumerate() {
            f.position = Vec3::new(3.0, FIGHTER_HALF_HEIGHT, -4.0 - gap * i as f32);
            f.facing = if i == 0 { Vec3::NEG_Z } else { Vec3::Z };
            f.set_bac(Arc::clone(&set));
        }
        w
    }

    /// Runs demo action `action`, whose hitboxes count once, for the player;
    /// returns hits by tick.
    fn swing(w: &mut BattleWorld, action: i32) -> Vec<(u32, HitResult)> {
        w.fighters[0].enter_skill(action, &Default::default());
        w.fighters[0].mob_action.spend_hitboxes();
        hits_by_tick(w)
    }

    fn hits_by_tick(w: &mut BattleWorld) -> Vec<(u32, HitResult)> {
        let mut out = Vec::new();
        for tick in 0..30 {
            w.step(&[PlayerInput::default(); 2]);
            out.extend(w.hits.iter().map(|h| (tick, h.clone())));
        }
        out
    }

    pub(crate) fn state_from_behind(f: &Fighter) -> usize {
        bdm_state(f, f.facing, false)
    }

    #[test]
    fn a_hitbox_hits_again_after_the_invincible_time() {
        let (_, len) = DEMO_HITBOX_FRAMES;
        let hits = |invincible_time, flags| {
            let mut set = set_with(|b| hitbox(b, 20).hitbox_flags = flags);
            let mut bdm = BdmFile::clone(set.chara_bdm.as_ref().unwrap());
            for sub in bdm.entries.iter_mut().flat_map(|e| &mut e.sub_entries) {
                sub.damage_type = toki_formats::bdm::damage_type::GUARD;
                sub.invincible_time = invincible_time;
                sub.remote_time = 0;
                sub.hit_stop = 0;
            }
            set.chara_bdm = Some(bdm);
            let mut w = duel(1.1, set);
            w.fighters[0].enter_skill(20, &Default::default());
            hits_by_tick(&mut w).len()
        };
        assert_eq!(hits(2, 0), usize::from(len as u16).div_ceil(2));
        assert_eq!(hits(100, 0), 1);
        assert_eq!(hits(2, item_flags::ONCE), 1);
    }

    /// The counter kick of Demon Flash Strike (2091) begins with such a hitbox.
    #[test]
    fn a_hit_without_invincible_time_does_not_stop_the_fight_for_ever() {
        let mut set = set_with(|b| hitbox(b, 20).hitbox_flags = 0);
        let mut bdm = BdmFile::clone(set.chara_bdm.as_ref().unwrap());
        for sub in bdm.entries.iter_mut().flat_map(|e| &mut e.sub_entries) {
            sub.damage_type = toki_formats::bdm::damage_type::NO_REACTION_1D;
            sub.invincible_time = 0;
            sub.remote_time = 5;
            sub.hit_stop = 5;
        }
        set.chara_bdm = Some(bdm);
        let mut w = duel(1.1, set);
        w.fighters[0].enter_skill(20, &Default::default());
        // It hits in each of its frames, with a pause after each.
        let mut hits = hits_by_tick(&mut w);
        hits.extend(hits_by_tick(&mut w).into_iter().map(|(t, h)| (t + 30, h)));
        assert_eq!(hits.len(), usize::from(DEMO_HITBOX_FRAMES.1 as u16));
        assert!(hits.windows(2).all(|h| h[1].0 - h[0].0 > 5), "{hits:?}");
    }

    #[test]
    fn every_shape_hits_once_per_swing() {
        for action in [20, 10, 12] {
            let mut w = duel(1.1, demo_bac_set());
            let hits = swing(&mut w, action);
            assert_eq!(hits.len(), 1, "action {action}: {hits:?}");
            let (tick, h) = &hits[0];
            let (from, len) = DEMO_HITBOX_FRAMES;
            assert!(
                (from as u32 - 1..=(from + len) as u32).contains(tick),
                "{tick}"
            );
            assert_eq!((h.attacker, h.victim), (0, 1));
            assert_eq!(h.hit_id, FIRST_HIT_ID);
            assert_eq!((h.attacker_layer, h.victim_layer), (0x20, 0x23));
            assert!(h.direction.distance(Vec3::NEG_Z) < 1e-5);
            let damage = w.hit_damage(h).unwrap().damage_amount;
            assert_eq!(damage as i32, action * 10);
            // The contact point is at the rival's body.
            let near = body_parts(&w.fighters[1]).iter().any(|p| {
                let axis = crate::stage_mesh::closest_on_segment(h.point, p.a, p.b);
                h.point.distance(axis) <= p.radius + 0.1
            });
            assert!(near, "action {action}: {}", h.point);

            // A new swing gets a new id and may hit again.
            let again = swing(&mut w, action);
            assert_eq!(again.len(), 1);
            assert_eq!(again[0].1.hit_id, FIRST_HIT_ID + 1);
        }
    }

    #[test]
    fn whiffs_out_of_reach_and_behind() {
        for action in [20, 10, 12] {
            assert!(swing(&mut duel(4.0, demo_bac_set()), action).is_empty());
        }
        let mut w = duel(1.1, demo_bac_set());
        w.fighters[1].position.z = w.fighters[0].position.z + 1.4;
        w.fighters[0].lock_on = None;
        assert!(swing(&mut w, 20).is_empty());
    }

    /// The shape of demo action 20 with this kind of hitbox, after `edit`.
    fn shape_of(shape_flags: u8, edit: impl FnOnce(&mut Fighter)) -> HitShape {
        let set = set_with(|bac| {
            let hb = hitbox(bac, 20);
            hb.hdr.start_time = 0;
            hb.hdr.duration = 10;
            (hb.shape_flags, hb.bone_index) = (shape_flags, SLOT_BASE);
            hb.params = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        });
        let mut w = duel(4.0, set);
        let f = &mut w.fighters[0];
        f.position = Vec3::Y * FIGHTER_HALF_HEIGHT;
        edit(f);
        f.mob_action.start_action(20);
        f.mob_action.advance();
        w.attack_volumes(0)[0].shape
    }

    #[test]
    fn hitboxes_have_the_size_of_the_fighter() {
        let halve = |f: &mut Fighter| f.shape.own_hits = 0.5;
        // Centre, other measures and radius.
        let parts = |shape| match shape {
            HitShape::Capsule {
                center, a, radius, ..
            } => (center, a - center, radius),
            HitShape::Box { center, half, .. } => (center, half, 0.0),
        };
        for flags in [0, 1, 2] {
            let (at, size, radius) = parts(shape_of(flags, |_| ()));
            let (half_at, half_size, half_radius) = parts(shape_of(flags, halve));
            assert!(at.length() > 3.0 && half_at.distance(at * 0.5) < 1e-4);
            assert!(half_size.distance(size * 0.5) < 1e-4);
            assert_eq!(half_radius, radius * 0.5);
        }
        let axes = |shape| match shape {
            HitShape::Box { axes, .. } => axes,
            _ => unreachable!(),
        };
        assert_eq!(axes(shape_of(2, |_| ())), axes(shape_of(2, halve)));
        // These kinds do not follow the size.
        for flags in [3, 4, 5] {
            assert_eq!(shape_of(flags, halve), shape_of(flags, |_| ()));
        }
    }

    #[test]
    fn the_spheres_of_a_body_have_its_size() {
        let mut w = duel(4.0, demo_bac_set());
        let f = &mut w.fighters[0];
        let usual = body_parts(f);
        (f.shape.head, f.shape.pelvis) = (2.0, 3.0);
        let large = body_parts(f);
        assert!(large.len() > 1 && large[0] == usual[0]);
        for (part, before) in large.iter().zip(&usual).skip(1) {
            // Only the head has a priority.
            let factor = if part.priority > 0 { 2.0 } else { 3.0 };
            assert_eq!(part.radius, before.radius * factor);
        }
    }

    #[test]
    fn own_side_is_hit_only_when_the_item_says_so() {
        let mut w = duel(1.1, demo_bac_set());
        w.fighters[1].team = Team::Alpha;
        assert!(swing(&mut w, 20).is_empty());

        let own = set_with(|b| hitbox(b, 20).hitbox_flags = item_flags::OWN_SIDE);
        let mut w = duel(1.1, own.clone());
        w.fighters[1].team = Team::Alpha;
        assert_eq!(swing(&mut w, 20).len(), 1);
        assert!(swing(&mut duel(1.1, own), 20).is_empty());
    }

    #[test]
    fn sensors_grabs_and_missing_damage_data_hit_nothing() {
        for flag in [item_flags::SENSOR, item_flags::GRABBED] {
            let set = set_with(|b| hitbox(b, 20).hitbox_flags = flag);
            assert!(swing(&mut duel(1.1, set), 20).is_empty());
        }
        let set = set_with(|b| hitbox(b, 20).bdm_entry_id = 999);
        assert!(swing(&mut duel(1.1, set), 20).is_empty());
        // No skill BDMs are loaded.
        let set = set_with(|b| hitbox(b, 20).bdm_bank = 2);
        assert!(swing(&mut duel(1.1, set), 20).is_empty());
    }

    #[test]
    fn tracking_hitboxes_need_a_lock_target() {
        let set = set_with(|b| hitbox(b, 20).shape_flags |= TRACKS_TARGET);
        assert_eq!(swing(&mut duel(1.1, set.clone()), 20).len(), 1);
        let mut w = duel(1.1, set);
        w.fighters[0].lock_on = None;
        assert!(swing(&mut w, 20).is_empty());
    }

    #[test]
    fn hitboxes_on_the_target_reach_any_distance() {
        let set = set_with(|b| {
            let item = hitbox(b, 20);
            item.hitbox_flags = item_flags::ON_TARGET;
            item.bone_index = 4;
        });
        assert_eq!(swing(&mut duel(9.0, set), 20).len(), 1);
    }

    #[test]
    fn hits_from_behind_use_their_own_version() {
        let mut w = duel(1.1, demo_bac_set());
        w.fighters[0].lock_on = None;
        w.fighters[1].facing = Vec3::NEG_Z;
        let hits = swing(&mut w, 20);
        assert_eq!(hits[0].1.bdm_state as usize, state_index::FROM_BEHIND);
        assert_eq!(w.hit_damage(&hits[0].1).unwrap().damage_amount, 203);
    }

    #[test]
    fn the_side_is_not_behind() {
        let mut w = duel(1.1, demo_bac_set());
        let f = &mut w.fighters[1];
        for (degrees, behind) in [(0.0f32, true), (74.0, true), (76.0, false), (180.0, false)] {
            let yaw = degrees.to_radians();
            f.facing = Vec3::new(crate::math::sin(yaw), 0.0, -crate::math::cos(yaw));
            let state = bdm_state(f, Vec3::NEG_Z, false);
            assert_eq!(state == state_index::FROM_BEHIND, behind, "{degrees}");
        }
    }

    #[test]
    fn contact_points() {
        let ball = |center, radius| HitShape::Capsule {
            center,
            a: center,
            b: center,
            radius,
        };
        let part = |a, b| BodyPart {
            a,
            b,
            radius: 0.5,
            priority: 0,
        };
        let at = Vec3::new;
        // A sphere against a sphere, and against the side of a capsule.
        let sphere = part(Vec3::ZERO, Vec3::ZERO);
        let post = part(at(0.0, 0.0, 0.0), at(0.0, 2.0, 0.0));
        let hit = ball(at(0.0, 1.0, 0.75), 0.5);
        assert_eq!(hit.touches(&post), Some(at(0.0, 1.0, 0.5)));
        assert_eq!(hit.touches(&sphere), None);
        let hit = ball(at(0.75, 0.0, 0.0), 0.5);
        assert_eq!(hit.touches(&sphere), Some(at(0.5, 0.0, 0.0)));
        // A box: halfway between its centre and the capsule's axis.
        let hit = HitShape::Box {
            center: at(0.0, 1.5, 1.0),
            half: Vec3::splat(0.6),
            axes: Mat3::IDENTITY,
        };
        assert_eq!(hit.touches(&post), Some(at(0.0, 1.5, 0.5)));
    }

    #[test]
    fn box_distance_matches_sampling() {
        let axes = Mat3::from_quat(Quat::from_array(quat_from_euler(0.3, 0.9, -0.5)));
        let (center, half) = (Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.5, 0.25, 1.5));
        let mut rng = crate::rng::EmRandom::new(5);
        let mut unit = || (rng.next_u32() >> 16) as f32 / 65536.0 * 8.0 - 4.0;
        for _ in 0..200 {
            let p = center + Vec3::new(unit(), unit(), unit());
            let q = center + Vec3::new(unit(), unit(), unit());
            let (on, at) = closest_to_box(p, q, center, half, axes);
            let best = (0..=400)
                .map(|i| {
                    let s = p + (q - p) * (i as f32 / 400.0);
                    let l = axes.transpose() * (s - center);
                    l.distance(l.clamp(-half, half))
                })
                .fold(f32::MAX, f32::min);
            assert!((on.distance(at) - best).abs() < 0.02, "{p} {q}");
            assert!(on.distance(at) <= best + 1e-4);
        }
    }

    #[test]
    fn hitboxes_pitch_with_fighter_orientation() {
        let set = set_with(|bac| {
            let hb = hitbox(bac, 20);
            hb.hdr.start_time = 0;
            hb.hdr.duration = 10;
            hb.shape_flags = 0; // sphere
            hb.bone_index = SLOT_BASE;
            hb.params = [0.0, 0.0, -2.0, 0.35, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        });
        let mut w = duel(1.4, set);
        // Place defender elevated ahead of an airborne attacker (~45° up).
        w.fighters[0].airborne = true;
        w.fighters[0].position = Vec3::new(0.0, 3.0, 0.0);
        w.fighters[0].facing = Vec3::NEG_Z;
        w.fighters[1].airborne = true;
        w.fighters[1].position = Vec3::new(0.0, 4.4, -1.4);
        w.fighters[1].facing = Vec3::Z;

        // Horizontal (pitch = 0): forward sphere at local (0, 0, -2.0) misses overhead target.
        w.fighters[0].mob_action.start_action(20);
        w.fighters[0].mob_action.advance();
        w.fighters[0].pitch = 0.0;
        w.update_hits(&[]);
        assert!(w.hits.is_empty(), "level hitbox must miss overhead target");

        // Pitched +45° up: the same forward hitbox tilts upward and connects.
        w.fighters[0].mob_action.start_action(20);
        w.fighters[0].mob_action.advance();
        w.fighters[0].pitch = std::f32::consts::FRAC_PI_4;
        w.update_hits(&[]);
        assert_eq!(w.hits.len(), 1, "pitched hitbox must connect overhead");
    }

    #[test]
    fn a_hitbox_at_the_feet_swings_about_the_pelvis() {
        use toki_formats::esk::{Bone, BoneTransform, Esk};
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
        let mut set = set_with(|bac| {
            let hb = hitbox(bac, 20);
            (hb.hdr.start_time, hb.hdr.duration) = (0, 10);
            (hb.shape_flags, hb.bone_index) = (0, SLOT_BASE);
            hb.params = [0.0; 10];
            hb.params[3] = 0.5;
        });
        let bones = vec![
            bone("b_C_Base", None, 0.0),
            bone("b_C_Pelvis", Some(0), 1.0),
        ];
        set.rig = Some(crate::pose::Rig::from_esk(&Esk {
            bones,
            ..Default::default()
        }));
        let mut w = duel(3.0, set);
        let f = &mut w.fighters[0];
        f.airborne = true;
        f.mob_action.start_action(20);
        f.mob_action.advance();
        f.pitch = std::f32::consts::FRAC_PI_2;
        let feet = f.feet();
        let volumes = w.attack_volumes(0);
        let HitShape::Capsule { center, .. } = volumes[0].shape else {
            panic!("not a sphere");
        };
        // The body lies on its back at the height of its pelvis, feet first toward -Z.
        let expected = feet + Vec3::new(0.0, 1.0, -1.0);
        assert!(center.distance(expected) < 1e-4, "{center} {expected}");
    }

    #[test]
    fn hit_ids_wrap_back_to_the_first() {
        let mut last = u32::MAX - 2;
        assert_eq!(BattleWorld::alloc_hit_id(&mut last), u32::MAX - 1);
        assert_eq!(BattleWorld::alloc_hit_id(&mut last), FIRST_HIT_ID);
    }

    /// Every team can hit every other one, and none its own, except for what
    /// is meant for its own side.
    #[test]
    fn any_two_teams_are_opponents() {
        let own_side = |team: Team| on_side(attack_layer(team), !team.is_rival());
        for a in Team::ALL {
            let mut world = BattleWorld::new_battle(&[a]);
            for b in Team::ALL {
                world.fighters.truncate(1);
                world.fighters.push(world.fighters[0].clone());
                world.fighters[1].team = b;
                assert_eq!(world.meets_body(attack_layer(a), 0, 1), a != b);
                assert_eq!(world.meets_body(own_side(a), 0, 1), a == b);
                let shot = |team: Team| (on_side(layer::SHOT_BODY_ALPHA, team.is_rival()), team);
                let reflects = (on_side(layer::REFLECT_SHOT, a.is_rival()), a);
                let rule = |v, s| shot_layer_met_by(v) == Some(s);
                assert_eq!(sides_meet(reflects, shot(b), rule), a != b);
                assert_eq!(sides_meet((attack_layer(a), a), shot(b), rule), a != b);
            }
        }
    }
}
