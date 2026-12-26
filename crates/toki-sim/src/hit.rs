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
//! - one hit per swing and target: the attacker's list of `{hit id, target}`
//!   (`Mob +0x1d40`), emptied when an action starts;
//! - of several body parts touched by one hitbox, the one with the highest
//!   priority counts: `Hit::QueueHitResult` (0x140146350);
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
//! - **Special bodies.** A few characters have other spheres (`Mob::vf16`),
//!   and a table scales the spheres of some more. Neither is applied.
//!
//! Not modeled: sensor items, items that need a grabbed victim, projectiles,
//! invincibility, and per-character hitbox scales (0x14085c850).

use glam::{Mat3, Quat, Vec3};
use toki_formats::bac::BacHitbox;
use toki_formats::bdm::{BdmEntry, BdmSubEntry, state_index};
use toki_formats::ean::quat_from_euler;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::{Fighter, Team};
use crate::mob_state::MobStateId;
use crate::pose::SLOT_BASE;
use crate::stage_mesh::closest_between_segments;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT};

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
}

/// The body layer an attack layer meets.
fn body_layer_hit_by(attack: u8) -> Option<u8> {
    match attack {
        layer::ATTACK_ALPHA => Some(layer::BODY_BETA),
        layer::ATTACK_BETA => Some(layer::BODY_ALPHA),
        _ => None,
    }
}

/// `Hit::GetAttackLayer`.
fn attack_layer(team: Team) -> u8 {
    match team {
        Team::Alpha => layer::ATTACK_ALPHA,
        Team::Beta => layer::ATTACK_BETA,
    }
}

/// `Hit::GetShotAttackLayer`, the layer of a fighter's body.
fn body_layer(team: Team) -> u8 {
    match team {
        Team::Alpha => layer::BODY_ALPHA,
        Team::Beta => layer::BODY_BETA,
    }
}

/// The layer `vf05` gives an item; its tests in the game's order. Grab items
/// never get here.
fn item_layer(item: &BacHitbox, team: Team) -> u8 {
    use item_flags::*;
    let beta = (team == Team::Beta) as u8;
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
        return attack_layer(match team {
            Team::Alpha => Team::Beta,
            Team::Beta => Team::Alpha,
        });
    }
    attack_layer(team)
}

/// `BdmBank`: which file a hitbox's BDM entry is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BdmBank {
    Cmn = 0,
    Chara = 1,
    Skill = 2,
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
    /// A box turns with the fighter (`body`), not with the bone.
    fn from_item(item: &BacHitbox, origin: Vec3, bone: Mat3, body: Mat3, lift: f32) -> Self {
        let p = &item.params;
        let center = origin + bone * Vec3::new(p[0], p[1] + lift, p[2]);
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
}

/// `m_targetMobSlotDA` for a tracking item that started without a target.
const NO_TARGET: i16 = 0xe;

/// One fighter hit by one hitbox this tick (`HitResultEntry`).
#[derive(Debug, Clone, PartialEq)]
pub struct HitResult {
    /// Indices in [`BattleWorld::fighters`].
    pub attacker: usize,
    pub victim: usize,
    pub hit_id: u32,
    /// Index of the hitbox item in the attacker's BAC entry.
    pub item: u16,
    /// Of the body part hit: 1 for the head, 0 for the rest.
    pub priority: i32,
    pub attacker_layer: u8,
    pub victim_layer: u8,
    /// `BacHitbox::hitbox_flags`.
    pub flags: u16,
    /// Where the two touch.
    pub point: Vec3,
    /// Unit direction from the attacker to the victim.
    pub direction: Vec3,
    /// Centre of the hitbox.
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
    for (slot, offset, radius, priority) in BODY_SPHERES {
        if f.mob_action.slot_transform(slot).is_some() {
            let (at, axes) = f.slot_world(slot);
            let center = at + axes * offset;
            parts.push(BodyPart {
                a: center,
                b: center,
                radius,
                priority,
            });
        }
    }
    parts
}

/// Cosine past which a hit comes from behind (0x14148a26c, 105 degrees off
/// the front).
const FROM_BEHIND: f32 = 0.258_819;

/// `Mob::vf74` (`0x1400c8bf0`): picks which of the ten BDM sub-entry versions
/// applies based on the victim's current state, posture, and hit direction.
fn bdm_state(victim: &Fighter, direction: Vec3, ignore_guard_status: bool) -> usize {
    let flat = Vec3::new(direction.x, 0.0, direction.z).normalize_or_zero();
    let from_behind = flat.dot(victim.facing) > FROM_BEHIND;
    match victim.mob_action.active_invulnerability() {
        Some(0x0D) => return state_index::GUARD,
        Some(5 | 0x15) if !ignore_guard_status => return state_index::GUARD,
        _ => {}
    }
    match victim.state.id {
        MobStateId::Bound => state_index::BOUND,
        MobStateId::Down => state_index::DOWN,
        // The states 0x27 to 0x2d, for which `Stun` stands in.
        MobStateId::Stun if matches!(victim.damage.last_bdm_type, 0x0C | 0x0E..=0x11 | 0x1F) => {
            state_index::DISABLED
        }
        state if state.is_stagger_state() => state_index::DISABLED,
        MobStateId::DamageAir
        | MobStateId::BlowDown
        | MobStateId::SpinDown
        | MobStateId::FloatDown => {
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
    /// The ground point the body stands on (`b_C_Base`).
    pub fn feet(&self) -> Vec3 {
        self.position - Vec3::Y * FIGHTER_HALF_HEIGHT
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
    /// there is no such bone.
    pub(crate) fn slot_world(&self, slot: u16) -> (Vec3, Mat3) {
        let body = self.orientation();
        match self.mob_action.slot_transform(slot) {
            Some(t) => {
                let bone = Mat3::from_quat(t.rot_quat().normalize());
                (
                    self.feet() + body * t.pos_vec3(),
                    body * bone * Mat3::from_diagonal(t.scale_vec3()),
                )
            }
            None => (self.feet(), body),
        }
    }
}

impl BattleWorld {
    /// The fighter that `index` is locked on to.
    pub(crate) fn lock_target_of(&self, index: usize) -> Option<usize> {
        let target = self.lock_on_target?;
        let other = if index == self.player_index {
            target
        } else if index == target {
            self.player_index
        } else {
            return None;
        };
        (other < self.fighters.len()).then_some(other)
    }

    /// `Hit::AllocHitId` (0x140147230).
    fn alloc_hit_id(last: &mut u32) -> u32 {
        *last = last.wrapping_add(1);
        if *last == u32::MAX {
            *last = FIRST_HIT_ID;
        }
        *last
    }

    /// `MobAction::vf05` for one fighter: this tick's attack volumes.
    fn attack_volumes(&mut self, owner: usize) -> Vec<AttackVolume> {
        let target = self.lock_target_of(owner);
        let mut out = Vec::new();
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
            if item.hitbox_flags & item_flags::SENSOR != 0 {
                continue;
            }
            if item.hitbox_flags & item_flags::GRABBED != 0
                && self.fighters[owner].state.id != MobStateId::LockSkill
            {
                continue;
            }
            let f = &self.fighters[owner];
            let (origin, bone, lift) = if item.bone_index == SLOT_BASE {
                let (base, _) = self.fighters[body].slot_world(SLOT_BASE);
                // Undoes the clip's own vertical motion of the base bone.
                let lift = f
                    .mob_action
                    .slot_transform(SLOT_BASE)
                    .map_or(0.0, |t| -t.pos_vec3().y);
                (base, self.fighters[stands].orientation(), lift)
            } else {
                let (at, axes) = self.fighters[body].slot_world(item.bone_index);
                (at, axes, 0.0)
            };
            let shape = HitShape::from_item(&item, origin, bone, f.orientation(), lift);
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
            });
        }
        out
    }

    /// Finds this tick's hits, from the fighters' positions after they moved.
    pub(crate) fn update_hits(&mut self) {
        self.hits.clear();
        let volumes: Vec<AttackVolume> = (0..self.fighters.len())
            .flat_map(|i| self.attack_volumes(i))
            .collect();
        for v in &volumes {
            for victim in 0..self.fighters.len() {
                if let Some(hit) = self.test(v, victim) {
                    self.fighters[v.owner]
                        .hits_dealt
                        .push((v.hit_id, victim as u32));
                    self.fighters[v.owner].mob_action.on_hitbox_hit(v.item);
                    self.hits.push(hit);
                }
            }
        }
    }

    fn test(&self, v: &AttackVolume, victim: usize) -> Option<HitResult> {
        let (attacker, f) = (&self.fighters[v.owner], &self.fighters[victim]);
        if f.is_invincible() {
            return None;
        }
        let victim_layer = body_layer(f.team);
        let self_only = v.flags & item_flags::SELF_ONLY != 0;
        if body_layer_hit_by(v.layer) != Some(victim_layer)
            || (victim == v.owner) != self_only
            || (v.only_target >= 0 && v.only_target as usize != victim)
            || attacker.hits_dealt.contains(&(v.hit_id, victim as u32))
        {
            return None;
        }
        // `Hit::QueueHitResult` keeps the first of equal priorities.
        let mut found: Option<(i32, Vec3)> = None;
        for part in body_parts(f) {
            if found.is_none_or(|(best, _)| best < part.priority)
                && let Some(point) = v.shape.touches(&part)
            {
                found = Some((part.priority, point));
            }
        }
        let (priority, point) = found?;
        // An id the file does not have is no hit (`Mob::vf73`).
        let bdm = attacker.mob_action.bac().bdm(v.bank, v.skill_slot)?;
        let entry = bdm.find(v.bdm_entry_id as i32)?;
        let ignore_guard =
            entry.sub_entries[0].flags & toki_formats::bdm::hit_flags::IGNORE_GUARD_STATUS != 0;
        let direction = (f.position - attacker.position).normalize_or_zero();
        Some(HitResult {
            attacker: v.owner,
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
            bdm_state: bdm_state(f, direction, ignore_guard) as u8,
            damage_bac: v.damage_bac,
            guard_damage_bac: v.guard_damage_bac,
            ki_bac: v.ki_bac,
        })
    }

    /// The BDM entry behind a hit, while the attacker keeps its files.
    pub fn hit_entry(&self, hit: &HitResult) -> Option<&BdmEntry> {
        self.fighters
            .get(hit.attacker)?
            .mob_action
            .bac()
            .bdm(hit.bank, hit.skill_slot)?
            .find(hit.bdm_entry_id as i32)
    }

    /// The version of the BDM entry that applies to the victim.
    pub fn hit_damage(&self, hit: &HitResult) -> Option<&BdmSubEntry> {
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
        } = self;
        attacker.checksum(h);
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
    }
}

#[cfg(test)]
mod tests {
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

    /// Runs demo action `action` for the player; returns hits by tick.
    fn swing(w: &mut BattleWorld, action: i32) -> Vec<(u32, HitResult)> {
        w.fighters[0].enter_skill(action, &Default::default());
        let mut out = Vec::new();
        for tick in 0..30 {
            w.step(&[PlayerInput::default(); 2]);
            out.extend(w.hits.iter().map(|h| (tick, h.clone())));
        }
        out
    }

    #[test]
    fn every_shape_hits_once_per_swing() {
        for action in [20, 10, 12] {
            let mut w = duel(1.1, demo_bac_set());
            // Only the hitboxes count here, not that the bodies push each other away.
            for f in &mut w.fighters {
                f.chara_collision = false;
            }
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
        w.lock_on_target = None;
        assert!(swing(&mut w, 20).is_empty());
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
        w.lock_on_target = None;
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
        w.lock_on_target = None;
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
        w.update_hits();
        assert!(w.hits.is_empty(), "level hitbox must miss overhead target");

        // Pitched +45° up: the same forward hitbox tilts upward and connects.
        w.fighters[0].hits_dealt.clear();
        w.fighters[0].mob_action.start_action(20);
        w.fighters[0].mob_action.advance();
        w.fighters[0].pitch = std::f32::consts::FRAC_PI_4;
        w.update_hits();
        assert_eq!(w.hits.len(), 1, "pitched hitbox must connect overhead");
    }

    #[test]
    fn hit_ids_wrap_back_to_the_first() {
        let mut last = u32::MAX - 2;
        assert_eq!(BattleWorld::alloc_hit_id(&mut last), u32::MAX - 1);
        assert_eq!(BattleWorld::alloc_hit_id(&mut last), FIRST_HIT_ID);
    }
}
