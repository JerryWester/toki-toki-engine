//! Projectiles: ki blasts, beams and everything else a `.bsa` file describes
//! (`XG::Game::Battle::Shot`).
//!
//! A BAC item of type 0x09 starts a shot. From then on the shot plays an entry
//! of its skill's `.bsa` file, which moves it, gives it volumes that hit, and
//! names the entry that comes next. Shots run after the fighters have moved and
//! before the hits are looked for.
//!
//! From the decomp:
//!
//! - start and place of a shot: `MobAction::vf15`, `Shot::Actor`;
//! - its time, moves, conditions and end: `Shot::BsaRunner`
//!   (`BsaRunner.cpp`, `ShotVfxOwner.cpp`);
//! - what happens when it meets something: `BsaRunner::HandleHit` and
//!   `HandleClash`;
//! - which files a shot can come from: `Shot::Manager`.
//!
//! The layers a shot meets in the stage come from the filter table in the
//! `#FMP` files (row `CheckWaterSurface`): not the invisible walls.
//!
//! Not modeled: shots of skills the fighter does not have equipped,
//! screen effects, skills that counter shots, the
//! effect volumes (item type 14), water, and the smaller or larger range
//! of some modes. See `docs/PLACEHOLDERS.md`.

use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::sync::Arc;

use glam::{Mat3, Quat, Vec3};
use toki_formats::bac::{BacProjectile, projectile_flags};
use toki_formats::bdm::{BdmFile, BdmHitEffect, hit_flags};
use toki_formats::bsa::{
    BsaClash, BsaCondition, BsaEntry, BsaFile, BsaHit, BsaHp, BsaItems, BsaMove, BsaShape,
    BsaVolume, condition_flags, entry_flags, move_flags, volume_flags,
};
use toki_formats::collision::layer as stage_layer;
use toki_formats::ean::quat_from_euler;

use crate::checksum::{Checksum, StateHasher};
use crate::clash::{self, LostShot};
use crate::fighter::{Fighter, Team};
use crate::hit::{BodyPart, HitShape, NO_TARGET, layer};
use crate::mob_state::MobStateId;
use crate::pose::SLOT_CHEST;
use crate::skill_level::LevelChange;
use crate::stage_mesh::Surface;
use crate::status::Barrier;
use crate::terrain::Terrain;
use crate::{BattleWorld, FIXED_DT, math};

/// One frame in the 16.16 time of a shot.
const FRAME: i32 = 0x1_0000;
/// How far from the middle of the stage a shot gets, per axis.
const RANGE: f32 = 200.0;
/// Shots of one file that a fighter can have, unless the item says otherwise.
const DEFAULT_MAX: usize = 36;
/// Counters of hits per shot.
const ATTRIBUTES: usize = 8;
/// Largest body slot; a larger `node` means none.
pub(crate) const LAST_SLOT: u8 = 0x22;
/// From this strength on nothing deflects a shot.
const UNSTOPPABLE: i16 = 100;
/// The guard's deflecting move.
const DEFLECT_ACTION: i32 = 0x102;

/// `BsaRunner::m_runnerFlags18`.
mod run {
    /// The entry has just started.
    pub const FIRST: u32 = 1 << 0;
    /// Over; the next update takes the shot away.
    pub const OVER: u32 = 1 << 1;
    /// Its time was told to run at another speed.
    pub const TIME_SET: u32 = 1 << 2;
    /// The way through the stage was looked at before.
    pub const SWEPT: u32 = 1 << 3;
    pub const HAS_HIT: u32 = 1 << 4;
    /// Has lost to another shot.
    pub const LOST: u32 = 1 << 5;
    /// Waits after a hit.
    pub const WAITING: u32 = 1 << 6;
    /// No hits left.
    pub const USED_UP: u32 = 1 << 7;
    /// Thrown off: hits nothing anymore.
    pub const THROWN_OFF: u32 = 1 << 8;
    pub const MET_GROUND: u32 = 1 << 9;
    pub const MET_STAGE: u32 = 1 << 10;
    pub const HOMING: u32 = 1 << 16;
    pub const BEAM: u32 = 1 << 19;
    pub const LOOKING: u32 = 1 << 21;
    pub const HOLD_FRAME: u32 = 1 << 22;
    pub const RETURNING: u32 = 1 << 23;
    pub const HIT_LANDED: u32 = 1 << 25;
    pub const HIT_GUARDED: u32 = 1 << 26;
}

/// A file of shots and the damage of these.
#[derive(Debug, Clone)]
pub struct ShotBank {
    /// As [`BacProjectile::category`] names it.
    pub category: i8,
    /// Number of the skill in that category.
    pub number: i32,
    /// Id of the skill, for [`BacProjectile::SKILL`].
    pub skill_id: i32,
    pub bsa: BsaFile,
    pub bdm: Option<BdmFile>,
}

impl ShotBank {
    /// Whether `item` starts one of these shots.
    pub fn has(&self, item: &BacProjectile) -> bool {
        match item.category {
            BacProjectile::SKILL => {
                self.category != BacProjectile::COMMON && self.skill_id == item.skill_id
            }
            BacProjectile::COMMON => self.category == BacProjectile::COMMON,
            category => self.category == category && self.number == item.skill_id,
        }
    }
}

/// Banks are static data, so their names say it all.
impl PartialEq for ShotBank {
    fn eq(&self, o: &Self) -> bool {
        (self.category, self.number) == (o.category, o.number)
    }
}

impl Checksum for ShotBank {
    fn checksum(&self, h: &mut StateHasher) {
        self.category.checksum(h);
        self.number.checksum(h);
    }
}

/// A shot that a fighter's action has started this tick.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShotRequest {
    pub item: BacProjectile,
    pub skill_slot: i32,
    pub is_charged: bool,
}

/// Has shots run at another speed, which their entries can wait for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShotTime {
    /// Category and id of their file, all of them without it.
    pub bank: Option<(i32, i32)>,
    pub scale: f32,
    pub duration: f32,
    /// Only the shots that wait for the largest speed.
    pub by_speed: bool,
}

/// What commands ask about a shot that is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiveShot {
    pub skill_slot: i32,
    /// The entry of its `.bsa` file that it plays.
    pub entry: usize,
    pub in_list: bool,
}

/// The action that a fighter does once none of a skill's shots is listed any
/// more (`Mob +0x63e0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ActionAfterShots {
    pub action: i32,
    pub skill_slot: i32,
    /// How long the shots have to be gone, in seconds.
    pub delay: f32,
    pub waited: f32,
}

/// What a fighter keeps about its shots.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Shooting {
    /// Shots to start; taken within the tick.
    pub requests: Vec<ShotRequest>,
    /// What the action asks of its shots; taken within the tick.
    pub times: Vec<ShotTime>,
    /// Skill slots whose hits landed or were held off since the action began
    /// (`Mob +0x1d40`).
    pub links: Vec<i32>,
    /// Its shots, one tick ago.
    pub live: Vec<LiveShot>,
    /// What to do when they are gone.
    pub after: Option<ActionAfterShots>,
    /// `Mob +0x54 & 0x80000000`: a shot got as near as its file asks.
    pub near: bool,
    /// `Mob +0x54 & 0x40000000`: the action has caught a shot.
    pub caught: bool,
    /// `Mob +0x58 & 0x1000000`: a shot of the fighter met the ground.
    pub met_ground: bool,
    /// `Mob +0x64 & 1`: ki blasts can be fired.
    pub ready: bool,
    ready_count: i32,
}

impl Shooting {
    /// What `MobPlayAction` clears.
    pub fn start_action(&mut self) {
        self.links.clear();
        self.after = None;
        self.near = false;
        self.caught = false;
        self.met_ground = false;
    }

    /// The counter `m_sub1fd0 +0x2f0`: ki blasts have to wait at first.
    pub fn count_ready(&mut self, has_target: bool) {
        const FRAMES: i32 = 5;
        self.ready_count += 1;
        if self.ready_count >= FRAMES && (!self.ready || !has_target) {
            self.ready = !self.ready;
            self.ready_count = -1;
        }
    }

    /// Whether a shot of the skill in `slot` is still under way.
    pub fn has_live(&self, slot: i32) -> bool {
        self.live.iter().any(|s| s.in_list && s.skill_slot == slot)
    }

    /// The end of `Mob`'s step of a frame (0x1400dc604): the action to do now
    /// that the shots are gone.
    pub fn action_after_shots(&mut self, seconds: f32) -> Option<i32> {
        let mut after = self.after?;
        // A shot of this tick is only asked for yet; in the game it is listed.
        let mut requests = self.requests.iter();
        let is_live = self.has_live(after.skill_slot)
            || requests.any(|r| {
                r.skill_slot == after.skill_slot && r.item.flags & projectile_flags::IN_SLOT != 0
            });
        let is_due = !is_live && after.waited >= after.delay;
        after.waited = if is_live { 0.0 } else { after.waited + seconds };
        self.after = (!is_due).then_some(after);
        is_due.then_some(after.action)
    }

    /// `Mob::vf57`: whether a clock of Temporal Holy Ray is set that is as large
    /// as the one that action `bac_id` sets. There are three sizes.
    pub fn has_clock_like(&self, slot: i32, bac_id: i16) -> bool {
        let entries = match bac_id % 100 {
            60 | 65 => 201..=212,
            30 | 35 => 101..=112,
            0 | 5 => 1..=12,
            _ => return false,
        };
        (self.live.iter()).any(|s| s.skill_slot == slot && entries.contains(&s.entry))
    }

    /// The rays of the clocks that wait to be fired.
    pub fn clocks_ready(&self, slot: i32) -> usize {
        let waits = |s: &&LiveShot| s.skill_slot == slot && (21..=32).contains(&s.entry);
        self.live.iter().filter(waits).count()
    }
}

/// `ShotAttrEntry`: counts the hits of the items with one attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Attribute {
    current: i32,
    /// -1 if no item has this attribute.
    max: i32,
    contact: bool,
}

impl Attribute {
    const NONE: Self = Self {
        current: 0,
        max: -1,
        contact: false,
    };
}

/// Something a shot shows this tick, for the renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShotEvent {
    /// Starts an effect. `on_fighter` puts it on the fighter instead of the shot.
    EffectStart {
        shot: u32,
        effect: ShotEffect,
        flags: u32,
        on_fighter: bool,
    },
    /// Keeps effects of the shot from following it for some frames; an
    /// `effect_id` below 0 means all of the package.
    EffectHold {
        shot: u32,
        bank: i16,
        package_id: i16,
        effect_id: i16,
        hold: u32,
        frames: i16,
    },
    /// Plays an effect in the stage: where the shot met it, or a clash.
    /// `surface` is the one it met, or nothing for the contact of a hit or a clash.
    Contact {
        shot: u32,
        effect: ShotEffect,
        surface: Option<Surface>,
    },
    /// The shot is over; its effects end.
    Over { shot: u32 },
}

/// A sound that a shot asks its fighter for (`MobSound`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotSound {
    pub shot: u32,
    /// Index of the fighter in [`BattleWorld::fighters`].
    pub owner: usize,
    pub skill_slot: i32,
    pub cue: SoundCue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCue {
    /// `BsaRunner::RunSound`; `flags` as in [`toki_formats::bsa::BsaSound`].
    Item { bank: u16, cue: i32, flags: u16 },
    /// The shot met the stage (`BsaRunner::OnStageHit`).
    Stage { bank: u16, cue: i32 },
    /// The shot is over: the sounds of its skill stop.
    Over,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShotEffect {
    pub bank: i16,
    pub package_id: i16,
    pub effect_id: i16,
    pub position: Vec3,
    pub direction: Vec3,
}

impl From<(&BdmHitEffect, Vec3, Vec3)> for ShotEffect {
    fn from((e, position, direction): (&BdmHitEffect, Vec3, Vec3)) -> Self {
        Self {
            bank: e.bank as i16,
            package_id: e.package_id,
            effect_id: e.effect_id,
            position,
            direction,
        }
    }
}

/// A volume of a shot, for one tick.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShotVolume {
    /// Index in [`BattleWorld::shots`].
    pub shot: usize,
    pub owner: usize,
    /// Index of the item in its section.
    pub item: usize,
    pub hit_id: u32,
    pub layer: u8,
    pub kind: VolumeKind,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum VolumeKind {
    /// Hits every fighter of the other side.
    HitAll(BsaHit),
    Hit {
        item: BsaHit,
        shape: HitShape,
        /// The only fighter it can hit, or [`NO_TARGET`].
        only_target: Option<i16>,
    },
    Clash {
        item: BsaClash,
        shape: HitShape,
    },
}

/// A projectile in flight (`Shot::Actor` with its `BsaRunner`).
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    /// Tells it from every other shot of the battle.
    pub id: u32,
    pub bank: Arc<ShotBank>,
    /// Index of the fighter in [`BattleWorld::fighters`].
    pub owner: usize,
    pub target: Option<usize>,
    /// Entry of the `.bsa` file that it plays.
    pub entry: usize,
    /// Skill slot of the action that started it, or -1.
    pub skill_slot: i32,
    /// Of a ki blast that was charged.
    pub is_charged: bool,
    /// In the fighter's list of shots of the skill (`Mob +0x18a0`).
    in_list: bool,
    /// How it was started; `None` for a shot that was sent back.
    spawn: Option<BacProjectile>,
    /// Its place is still to be worked out.
    pending: bool,
    /// Frames until the place is worked out again (the target is in the air).
    delay: f32,
    offset: Vec3,
    flags: u32,
    entry_flags: u32,
    /// 16.16 frames of the entry.
    frame: i32,
    prev_frame: i32,
    loops: i32,
    /// Rest after a hit, and what is left of the first frame then.
    wait: i32,
    rest: i32,
    time_scale: f32,
    pub position: Vec3,
    pub prev_position: Vec3,
    /// Where a beam starts.
    pub base: Vec3,
    pub direction: Vec3,
    pub prev_direction: Vec3,
    pub velocity: Vec3,
    acceleration: Vec3,
    up: Vec3,
    /// Its axes. It flies along `-Z`.
    pub axes: Mat3,
    /// The bone that it follows, one tick ago.
    attach: (Vec3, Mat3),
    /// Largest angle to turn by, for homing and return.
    turn_angle: f32,
    turn_rate: Vec3,
    turn_at_once: bool,
    node: i8,
    look_rate: f32,
    radius: f32,
    last_contact: Vec3,
    contact_rate: f32,
    attributes: [Attribute; ATTRIBUTES],
    hit_ids: BTreeMap<u16, u32>,
    clash_ids: BTreeMap<u16, u32>,
    pub hp: f32,
    max_hp: f32,
    /// Entry for when the fighter changes state.
    next_on_state: Option<usize>,
    owner_state: MobStateId,
    /// Attack value of its hits (`Mob::vf29`).
    pub attack: f32,
    deflected: bool,
    absorbed: bool,
    /// Strength of the hit that last lost to another shot, and where.
    lost_to_shot: Option<(i16, Vec3)>,
}

/// What a shot or its fighter's action asks of the shots.
struct TimeChange {
    owner: usize,
    time: ShotTime,
}

/// What the shots see of the battle while they run.
struct Scene<'a> {
    world: &'a mut BattleWorld,
    terrain: Arc<Terrain>,
    /// Owner and skill slot of every listed shot.
    listed: Vec<(usize, i32)>,
    volumes: Vec<ShotVolume>,
    times: Vec<TimeChange>,
    lost: Vec<LostShot>,
}

/// The bone of a `node`, if it names one.
fn node_of(f: &Fighter, node: i8) -> Option<Vec3> {
    let slot = node as u8;
    (slot <= LAST_SLOT).then(|| f.slot_world(u16::from(slot)).0)
}

fn unscaled(m: Mat3) -> Mat3 {
    Mat3::from_cols(
        m.x_axis.normalize_or_zero(),
        m.y_axis.normalize_or_zero(),
        m.z_axis.normalize_or_zero(),
    )
}

/// `SetRotationXYZ`: turns about X, then Y, then Z.
fn euler(x: f32, y: f32, z: f32) -> Mat3 {
    Mat3::from_quat(Quat::from_array(quat_from_euler(x, y, z)))
}

/// `QuatFromTwoVectors`: the shortest turn between two unit vectors.
fn turn_between(from: Vec3, to: Vec3) -> Quat {
    let half = from + to;
    if half.length_squared() < 1e-12 {
        // Opposite: half a turn about any axis across.
        let axis = from.any_orthonormal_vector();
        return Quat::from_xyzw(axis.x, axis.y, axis.z, 0.0);
    }
    let half = half.normalize();
    let axis = from.cross(half);
    Quat::from_xyzw(axis.x, axis.y, axis.z, from.dot(half))
}

pub(crate) fn slerp(from: Quat, to: Quat, rate: f32) -> Quat {
    if rate <= 0.0 {
        return from;
    }
    if rate >= 1.0 {
        return to;
    }
    let mut dot = from.dot(to);
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    dot = dot.abs();
    let (mut a, mut b) = (1.0 - rate, rate);
    if dot < 0.999_999_9 {
        let angle = math::acos(dot);
        let inverse = 1.0 / (1.0 - dot * dot).sqrt();
        b = math::sin(angle * b) * inverse;
        a = math::sin(a * angle) * inverse;
    }
    b *= sign;
    Quat::from_xyzw(
        from.x * a + to.x * b,
        from.y * a + to.y * b,
        from.z * a + to.z * b,
        from.w * a + to.w * b,
    )
}

/// Degrees between two unit vectors.
fn angle_between(a: Vec3, b: Vec3) -> f32 {
    math::acos(a.dot(b).clamp(-1.0, 1.0)) * (180.0 / PI)
}

impl Shot {
    fn new(
        id: u32,
        bank: Arc<ShotBank>,
        entry: usize,
        owner: usize,
        target: Option<usize>,
        fighter: &Fighter,
    ) -> Self {
        let mut shot = Self {
            id,
            bank,
            owner,
            target,
            entry,
            skill_slot: fighter.mob_action.active_skill_slot(),
            is_charged: false,
            in_list: false,
            spawn: None,
            pending: true,
            delay: 0.0,
            offset: Vec3::ZERO,
            flags: run::FIRST,
            entry_flags: 0,
            frame: 0,
            prev_frame: -FRAME,
            loops: 0,
            wait: 0,
            rest: 0,
            time_scale: 1.0,
            position: Vec3::ZERO,
            prev_position: Vec3::ZERO,
            base: Vec3::ZERO,
            direction: Vec3::NEG_Z,
            prev_direction: Vec3::NEG_Z,
            velocity: Vec3::ZERO,
            acceleration: Vec3::ZERO,
            up: fighter.orientation().y_axis,
            axes: Mat3::IDENTITY,
            attach: (Vec3::ZERO, Mat3::IDENTITY),
            turn_angle: 0.0,
            turn_rate: Vec3::ZERO,
            turn_at_once: false,
            node: -1,
            look_rate: 0.0,
            radius: 0.0,
            last_contact: Vec3::new(0.0, -RANGE, 0.0),
            contact_rate: 0.0,
            attributes: [Attribute::NONE; ATTRIBUTES],
            hit_ids: BTreeMap::new(),
            clash_ids: BTreeMap::new(),
            hp: 0.0,
            max_hp: 0.0,
            next_on_state: None,
            owner_state: fighter.state.id,
            attack: fighter.shot_attack(),
            deflected: false,
            absorbed: false,
            lost_to_shot: None,
        };
        shot.start_entry(entry);
        shot
    }

    /// Whether it can hit anyone at the moment.
    pub fn is_attacking(&self) -> bool {
        let hits = self.data().map_or(&[][..], |entry| entry.hits());
        !self.is_over() && (hits.iter()).any(|h| self.is_due(h.frames.first, h.frames.last, false))
    }

    fn data(&self) -> Option<&BsaEntry> {
        self.bank.bsa.entry(self.entry)
    }

    /// The frame of the entry that it plays, in 60ths of a second.
    pub fn frame(&self) -> f32 {
        self.frame as f32 / FRAME as f32
    }

    pub fn is_over(&self) -> bool {
        self.flags & run::OVER != 0
    }

    /// Frames that the last tick took it on by.
    pub fn step(&self) -> f32 {
        (self.frame - self.prev_frame) as f32 / FRAME as f32
    }

    /// Whether it hits from its start to where it is now.
    pub fn is_beam(&self) -> bool {
        self.flags & run::BEAM != 0
    }

    /// How far it has come from its start, which its effects are drawn along
    /// (`ShotVfxOwner::vf15`).
    pub fn reach(&self) -> f32 {
        self.prev_position.distance(self.base)
    }

    fn has_hp(&self) -> bool {
        self.spawn
            .is_some_and(|s| s.flags & projectile_flags::HAS_HP != 0)
    }

    fn spawned_with(&self, flag: u16) -> bool {
        self.spawn.is_some_and(|s| s.flags & flag != 0)
    }

    /// `Shot::Actor::TransitionEntry`: takes up an entry, with new hits.
    fn start_entry(&mut self, id: usize) {
        let Some(entry) = self.bank.bsa.entry(id) else {
            return;
        };
        self.entry = id;
        self.entry_flags = entry.flags;
        self.loops = 0;
        self.attributes = [Attribute::NONE; ATTRIBUTES];
        for hit in entry.hits() {
            let slot = usize::try_from(hit.item.attribute).ok();
            if let Some(a) = slot.and_then(|i| self.attributes.get_mut(i)) {
                a.max = a.max.max(i32::from(hit.item.hits));
            }
        }
        if !entry.hits().is_empty() {
            self.flags &= !run::USED_UP;
            self.hit_ids.clear();
        }
        if !entry.clashes().is_empty() {
            self.clash_ids.clear();
        }
    }

    /// `Shot::Actor::vf06`: goes on with another entry where it is. One that
    /// the file does not have is ignored.
    fn change_entry(&mut self, id: i16) {
        let Some(id) = usize::try_from(id).ok() else {
            return;
        };
        let Some(offset) = self.bank.bsa.entry(id).map(|e| Vec3::from(e.offset)) else {
            return;
        };
        self.start_entry(id);
        self.prev_position = self.position;
        self.position += offset;
    }

    /// `BsaRunner::Cancel(0)`: goes on with the entry that follows, or ends.
    fn finish_entry(&mut self) {
        let next = self.data().and_then(|e| {
            e.next_entry(
                self.flags & run::HAS_HIT != 0,
                self.flags & run::MET_STAGE != 0,
                self.flags & run::MET_GROUND != 0,
            )
        });
        self.go_on(next);
    }

    fn go_on(&mut self, next: Option<usize>) {
        let Some(next) = next else {
            self.flags |= run::OVER;
            return;
        };
        self.change_entry(next as i16);
        self.frame = 0;
        self.prev_frame = -FRAME;
        self.loops = 0;
        self.flags = (self.flags & run::SWEPT) | run::FIRST;
    }

    /// Whether a fighter has absorbed it.
    pub fn is_absorbed(&self) -> bool {
        self.absorbed
    }

    /// `BsaRunner::SetTimeScale`.
    fn set_time_scale(&mut self, scale: f32, duration: f32) {
        self.entry_flags &= !entry_flags::LOOP;
        self.flags |= run::TIME_SET;
        if duration > 0.0 {
            self.flags |= run::HOLD_FRAME;
        }
        self.time_scale = scale;
    }

    /// `Shot::Actor::GetSpeedMetric`.
    fn speed_metric(&self, scale: f32) -> f32 {
        const METRIC: u16 = 0x10;
        self.data()
            .map(|e| e.conditions())
            .unwrap_or_default()
            .iter()
            .filter(|c| c.item.kind == 5 && c.item.flags & METRIC != 0 && c.item.value == scale)
            .fold(-1.0, |best: f32, c| best.max(c.item.metric))
    }

    // ------------------------------------------------------------------
    // Start
    // ------------------------------------------------------------------

    /// `Shot::Actor::ComputeBoneOffset`.
    fn bone_point(&self, f: &Fighter, offset: Vec3) -> Vec3 {
        let (at, axes) = f.slot_world(self.spawn.map_or(0, |s| s.bone));
        if self.spawned_with(projectile_flags::UNSCALED) {
            at + unscaled(axes) * offset
        } else {
            at + axes * offset
        }
    }

    /// `Shot::Actor::ApplyYawRelativeOffset`: `offset` along the level way from
    /// the fighter to the start.
    fn turned_offset(&self, owner: &Fighter, offset: Vec3) -> Vec3 {
        let way = self.base - owner.center();
        let level = Vec3::new(way.x, 0.0, way.z).normalize_or(Vec3::Z);
        turn_between(Vec3::Z, level) * offset
    }

    /// `Shot::Actor::ComputeTargetPredictivePos`: where the target will be.
    fn add_predicted(&mut self, world: &BattleWorld, offset: Vec3) {
        let owner = &world.fighters[self.owner];
        let Some(target) = self.target.map(|t| &world.fighters[t]) else {
            self.base += self.bone_point(owner, offset) + owner.facing * 5.0;
            return;
        };
        let step = target.velocity * FIXED_DT;
        let mut lead = step * self.spawn.map_or(1.0, |s| s.hp_or_lead);
        match target.state.id as i32 {
            0x13..=0x17 => lead = step,
            // Thrown: hides the shot below the stage and looks again later.
            0x20 | 0x21 => {
                self.delay = 20.0;
                lead = Vec3::new(0.0, -150.0, 0.0);
            }
            _ => {}
        }
        self.base += target.center() + lead;
    }

    /// `Shot::Actor::InitSpawnTransform`.
    fn place(&mut self, world: &BattleWorld) {
        let owner = &world.fighters[self.owner];
        if let Some(item) = self.spawn {
            let offset = Vec3::from(item.offset);
            self.offset = offset;
            match item.position_mode {
                0 | 2 | 3 => self.base += self.bone_point(owner, offset),
                1 => match self.target {
                    Some(t) => self.base += self.bone_point(&world.fighters[t], offset),
                    None => self.base += self.bone_point(owner, offset) + owner.facing * 5.0,
                },
                4 => self.add_predicted(world, offset),
                5 => {
                    // `MobStateUtil::GetTargetPos`.
                    self.base = match world.lock_target_of(self.owner) {
                        Some(target) => world.fighters[target].feet(),
                        None => self.base + self.bone_point(owner, Vec3::ZERO),
                    };
                    self.base += self.turned_offset(owner, offset);
                }
                6 => {
                    self.add_predicted(world, Vec3::ZERO);
                    self.base += self.turned_offset(owner, offset);
                }
                _ => {}
            }
        }
        self.position = self.base;
        self.prev_position = self.base;
        if let Some(item) = self.spawn {
            let way = match item.direction_mode {
                0 => Some(owner.slot_world(item.bone).1 * Vec3::NEG_Z),
                1 => Some(match self.target {
                    Some(t) => world.fighters[t].center() - self.base,
                    // Level, however the fighter leans (`Mob +0x1cd0`).
                    None => owner.facing,
                }),
                3 => {
                    let [x, y, z] = item.angles;
                    let mut way = euler(x, y, z) * owner.orientation() * Vec3::NEG_Z;
                    way.y += owner.aim.pitch;
                    Some(way)
                }
                _ => None,
            };
            if let Some(way) = way {
                self.direction = way.normalize_or(owner.facing);
            }
        }
        self.prev_direction = self.direction;
        self.update_axes();
    }

    /// The end of `Shot::Actor::vf00`'s delay.
    fn place_again(&mut self, world: &BattleWorld) {
        if let Some(item) = self.spawn {
            if let Some(t) = self.target.map(|t| &world.fighters[t]) {
                let step = t.velocity * FIXED_DT;
                self.base = t.center() + step * 0.5 * item.hp_or_lead;
            }
            if item.position_mode == 6 {
                self.base +=
                    self.turned_offset(&world.fighters[self.owner], Vec3::from(item.offset));
            }
        }
        self.position = self.base;
        self.prev_position = self.base;
    }

    /// `Shot::Actor::UpdateWorldMatrix`.
    fn update_axes(&mut self) {
        const LEVEL: u32 = 1 << 10;
        if self.entry_flags & LEVEL != 0 {
            let front = if self.direction.z > 0.0 {
                Vec3::Z
            } else {
                Vec3::NEG_Z
            };
            let flat = Vec3::new(self.direction.x, 0.0, self.direction.z);
            let half = (front + flat).normalize_or(front);
            let way = half * 2.0 * half.dot(front) - front;
            self.axes = Mat3::from_cols(Vec3::NEG_Y.cross(way), Vec3::Y, -way);
            return;
        }
        let back = -self.direction;
        // A shot straight up or down has no use for its last `up`.
        let right = self
            .up
            .cross(back)
            .try_normalize()
            .unwrap_or_else(|| back.any_orthonormal_vector());
        self.up = back.cross(right);
        self.axes = Mat3::from_cols(right, self.up, back);
    }

    fn turn_to(&mut self, way: Vec3) {
        self.direction = way.normalize_or(self.direction);
    }

    // ------------------------------------------------------------------
    // Each tick
    // ------------------------------------------------------------------

    /// `Shot::Actor::vf00`. False once the shot is gone.
    fn tick(&mut self, index: usize, scene: &mut Scene<'_>) -> bool {
        if self.delay > 0.0 {
            self.delay -= 1.0;
            if self.delay <= 0.0 {
                self.delay = 0.0;
                self.place_again(scene.world);
            }
        }
        if self.pending {
            self.place(scene.world);
            self.pending = false;
        }
        if self.is_over() {
            return false;
        }
        self.update(scene);
        self.update_axes();
        // `BsaRunner::PostTick`: the rest runs where it is now.
        if !self.is_over() {
            self.run_effects(scene);
            self.run_volumes(index, scene);
        }
        true
    }

    /// `BsaRunner::Update`.
    fn update(&mut self, scene: &mut Scene<'_>) {
        let owner_state = scene.world.fighters[self.owner].state.id;
        if self.entry_flags & entry_flags::END_WITH_STATE != 0 && self.owner_state != owner_state {
            match self.next_on_state {
                Some(next) => self.go_on(Some(next)),
                None => self.flags |= run::OVER,
            }
        }
        if self.is_over() {
            return;
        }
        let mut step = if self.flags & run::FIRST != 0 {
            0.0
        } else {
            FIXED_DT
        };
        if self.entry_flags & entry_flags::OWNER_TIME != 0 {
            let owner = &scene.world.fighters[self.owner];
            step *= if owner.damage.in_hitstop {
                0.0
            } else {
                owner.damage.speed()
            };
        }
        if self.check_end(scene) {
            self.finish_entry();
        }
        if !self.is_over() && !self.advance_time(step) {
            self.finish_entry();
        }
        if self.is_over() {
            return;
        }
        self.follow_owner(scene.world);
        self.next_on_state = None;
        if self.flags & run::WAITING == 0 {
            // A met condition starts over, maybe in another entry.
            for _ in 0..64 {
                if !self.run_conditions(scene) {
                    self.run_moves(scene.world);
                    break;
                }
            }
            self.fly(scene.world, step);
        }
        self.flags &= !(run::HIT_LANDED | run::HIT_GUARDED | run::HAS_HIT | run::FIRST);
    }

    /// `BsaRunner::CheckEnd`: whether the entry ends early.
    fn check_end(&mut self, scene: &mut Scene<'_>) -> bool {
        let ends_on_hit = self.entry_flags & entry_flags::END_ON_HIT != 0;
        let mut used_up = self.wait <= 0;
        let mut one_full = false;
        for a in &mut self.attributes {
            if a.contact {
                a.current += 1;
            }
            if a.max == 0 || a.current < a.max {
                used_up = false;
            }
            one_full |= a.max > 0 && a.current >= a.max;
            a.contact = false;
        }
        if used_up && self.attributes.iter().any(|a| a.max != -1) {
            self.flags = (self.flags & !run::HOMING) | run::USED_UP;
            if self.flags & run::LOST != 0 || ends_on_hit {
                if self.flags & run::LOST != 0
                    && let Some((power, point)) = self.lost_to_shot
                    && power >= clash::MIN_POWER
                {
                    scene.lost.push(LostShot {
                        shot: self.id,
                        owner: self.owner,
                        power,
                        point,
                    });
                }
                self.flags &= !run::LOOKING;
                return true;
            }
        }
        if one_full && ends_on_hit {
            self.flags &= !run::LOOKING;
            return true;
        }
        if self.flags & run::WAITING != 0 {
            return false;
        }
        if self.position.abs().max_element() > RANGE {
            return true;
        }
        self.meets_stage(scene)
    }

    /// The part of `CheckEnd` that looks along the last step.
    fn meets_stage(&mut self, scene: &mut Scene<'_>) -> bool {
        let swept = self.flags & run::SWEPT != 0;
        if self.position == self.prev_position && swept {
            return false;
        }
        let radius = if self.radius > 0.0 { self.radius } else { 0.5 };
        let ahead = self.direction * radius;
        let to = self.position + ahead;
        let mut from = self.prev_position;
        if !swept {
            // The first time the way begins at the fighter.
            if self.spawn.is_some_and(|s| s.bone != 0) {
                let feet = scene.world.fighters[self.owner].feet();
                (from.x, from.z) = (feet.x, feet.z);
            } else {
                from -= ahead;
            }
        }
        self.flags |= run::SWEPT;
        let mut ends = false;
        let terrain = Arc::clone(&scene.terrain);
        for hit in terrain.ray_hits(from, to, stops_shots) {
            let near = radius.min(3.0);
            if self.last_contact.distance_squared(hit.point) < near * near {
                continue;
            }
            self.last_contact = hit.point;
            ends |= self.on_stage_hit(scene, hit.point, hit.normal, hit.surface());
        }
        ends
    }

    /// `BsaRunner::OnStageHit`: whether the contact ends the entry.
    fn on_stage_hit(
        &mut self,
        scene: &mut Scene<'_>,
        point: Vec3,
        normal: Vec3,
        surface: Surface,
    ) -> bool {
        let shot = self.id;
        for e in self.data().map(|e| &*e.stage_effects).unwrap_or_default() {
            scene.world.shot_events.push(ShotEvent::Contact {
                shot,
                effect: ShotEffect {
                    bank: e.bank,
                    package_id: e.package_id,
                    effect_id: e.effect_id,
                    position: point,
                    direction: normal,
                },
                surface: Some(surface),
            });
        }
        if let Some(entry) = self.data() {
            for sound in (0..).map_while(|i| entry.stage_sound(i)) {
                scene.world.shot_sounds.push(self.sound(SoundCue::Stage {
                    bank: sound.bank,
                    cue: sound.cue,
                }));
            }
        }
        if surface.layer == stage_layer::GROUND {
            self.flags |= run::MET_GROUND;
            scene.world.fighters[self.owner].shooting.met_ground = true;
            if self.entry_flags & entry_flags::END_ON_GROUND != 0 {
                return true;
            }
        }
        self.flags |= run::MET_STAGE;
        self.entry_flags & entry_flags::END_ON_STAGE != 0
    }

    /// `BsaRunner::AdvanceTime`: false at the end of the entry.
    fn advance_time(&mut self, step: f32) -> bool {
        if self.flags & run::FIRST != 0 {
            return true;
        }
        let mut step = (step * 60.0 * FRAME as f32) as i32;
        self.prev_frame = self.frame;
        if self.flags & (run::HAS_HIT | run::LOST) == run::HAS_HIT {
            if self.wait > 0 {
                self.flags |= run::WAITING;
            }
            self.rest = (FRAME - step).max(0);
            return true;
        }
        if self.flags & run::HOLD_FRAME != 0 {
            self.flags &= !run::HOLD_FRAME;
            return true;
        }
        if self.rest != 0 {
            self.rest -= step;
            if self.rest >= 0 {
                return true;
            }
            step = -self.rest;
            self.rest = 0;
        }
        if self.wait > 0 {
            self.wait -= step;
            return true;
        }
        self.frame += step;
        let (end, loop_start) = self
            .data()
            .map_or((0, 0), |e| (i32::from(e.end), i32::from(e.loop_start)));
        if self.frame >= end << 16 {
            if self.entry_flags & entry_flags::LOOP == 0 || end <= loop_start {
                return false;
            }
            self.frame -= (end - loop_start) << 16;
            self.prev_frame = self.frame - step;
            self.loops += 1;
        }
        self.flags &= !(run::LOST | run::WAITING);
        true
    }

    /// The bone of the fighter that the shot follows
    /// (`Shot::Actor::GetOwnerAttachMatrix`).
    fn attach_point(&self, world: &BattleWorld) -> (Vec3, Mat3) {
        world.fighters[self.owner].slot_world(self.spawn.map_or(0, |s| s.bone))
    }

    /// `BsaRunner::FollowOwner`: ends the last step and moves with the fighter.
    fn follow_owner(&mut self, world: &BattleWorld) {
        if self.contact_rate > 0.0 {
            let way = self.position - self.prev_position;
            self.position = self.prev_position + way * self.contact_rate;
            self.contact_rate = 0.0;
        }
        self.prev_position = self.position;
        self.prev_direction = self.direction;
        let follows = |flag| self.entry_flags & flag != 0;
        if !follows(entry_flags::FOLLOW_OWNER) {
            return;
        }
        let owner = &world.fighters[self.owner];
        let loose = (follows(entry_flags::NO_FOLLOW_DAMAGE) && owner.state.id.is_damage_state())
            || (follows(entry_flags::NO_FOLLOW_KO) && owner.is_exhausted())
            || (follows(entry_flags::NO_FOLLOW_VF62) && owner.stats.ko);
        let first = self.flags & run::FIRST != 0;
        if loose && !first {
            return;
        }
        let (at, axes) = self.attach_point(world);
        if !loose && !first {
            let change = axes * self.attach.1.inverse();
            if self.spawned_with(projectile_flags::KEEPS_PLACE) {
                let turned = if self.spawned_with(projectile_flags::UNSCALED) {
                    unscaled(axes)
                } else {
                    axes
                };
                self.position = at + turned * self.offset;
                self.base = self.position;
                self.turn_to(axes * Vec3::NEG_Z);
            } else {
                self.base += at - self.attach.0;
                self.position = at + change * (self.position - self.attach.0);
                self.turn_to(change * self.direction);
            }
            self.velocity = change * self.velocity;
        }
        self.attach = (at, axes);
    }

    /// `BsaRunner::Move`: turns to the target or back and does the step.
    fn fly(&mut self, world: &BattleWorld, step: f32) {
        let target = self.target.map(|t| &world.fighters[t]);
        // Without a target of its own it goes for the fighter's.
        let locked = world
            .lock_target_of(self.owner)
            .map(|t| target.unwrap_or(&world.fighters[t]));
        if self.flags & run::HOMING != 0
            && let Some(target) = locked
        {
            let bone = node_of(target, self.node);
            let goal = bone.unwrap_or(target.feet());
            let to = (goal - self.position).normalize_or_zero();
            if angle_between(to, self.direction) > self.turn_angle {
                self.flags &= !run::HOMING;
            } else {
                let way = self.velocity.normalize_or_zero();
                let mut to = goal - self.position;
                if bone.is_none() {
                    to.y += 1.0;
                }
                if self.velocity.length_squared() > 0.1 && to.length_squared() > 0.1 {
                    let mut turn = self.turn_rate * to.normalize();
                    if step > f32::EPSILON {
                        turn *= step * 60.0;
                    }
                    self.velocity = (way + turn).normalize_or(way) * self.velocity.length();
                }
            }
        }
        if self.flags & run::LOOKING != 0 {
            self.velocity = Vec3::ZERO;
            self.acceleration = Vec3::ZERO;
            if let Some(target) = locked {
                let goal = node_of(target, self.node).unwrap_or_else(|| target.center());
                let to = (goal - self.position).normalize_or(self.direction);
                let turn = slerp(
                    turn_between(Vec3::NEG_Z, self.direction),
                    turn_between(Vec3::NEG_Z, to),
                    self.look_rate,
                );
                self.turn_to(turn * Vec3::NEG_Z);
            }
        }
        if self.flags & run::RETURNING != 0 {
            self.fly_back(&world.fighters[self.owner]);
        }
        self.velocity += self.acceleration * step;
        self.position += self.velocity * step;
        if self.velocity.length_squared() > 0.001 {
            self.turn_to(self.velocity);
        }
    }

    fn fly_back(&mut self, owner: &Fighter) {
        let bone = node_of(owner, self.node);
        let goal = bone.unwrap_or(owner.feet());
        if !self.turn_at_once {
            let to = (goal - self.position).normalize_or_zero();
            if angle_between(to, self.direction) > self.turn_angle {
                self.flags &= !run::RETURNING;
                return;
            }
        }
        let mut to = goal - self.position;
        if bone.is_none() {
            to.y += 1.0;
        }
        if self.velocity.length_squared() > 0.1 && to.length_squared() > 0.1 {
            let mut to = to.normalize();
            if self.turn_at_once {
                self.turn_at_once = false;
            } else {
                to = (self.velocity.normalize() + self.turn_rate * to).normalize_or(to);
            }
            self.velocity = to * self.velocity.length();
        }
    }

    // ------------------------------------------------------------------
    // Items
    // ------------------------------------------------------------------

    /// `BsaRunner::RunItems`' test of an item's frames.
    fn is_due(&self, first: i16, last: i16, once: bool) -> bool {
        let (first, last) = (i32::from(first) << 16, i32::from(last) << 16);
        if self.frame < first {
            return false;
        }
        if once {
            self.prev_frame < first
        } else {
            self.frame < last
        }
    }

    /// Runs the conditions until one is met; true if one was.
    fn run_conditions(&mut self, scene: &mut Scene<'_>) -> bool {
        let bank = Arc::clone(&self.bank);
        let Some(entry) = bank.bsa.entry(self.entry) else {
            return false;
        };
        entry.conditions().iter().any(|c| {
            self.is_due(c.frames.first, c.frames.last, false) && self.run_condition(&c.item, scene)
        })
    }

    /// `BsaRunner::RunCondition`.
    fn run_condition(&mut self, item: &BsaCondition, scene: &mut Scene<'_>) -> bool {
        let has = |flag| self.flags & flag != 0;
        let waits = has(run::WAITING);
        let met = match item.kind {
            0 => true,
            1 | 2 => has(run::HAS_HIT),
            3 => !waits && scene.terrain.blocks_ray(self.prev_position, self.position),
            4 if !waits => {
                let target = scene
                    .world
                    .lock_target_of(self.owner)
                    .map(|t| self.target.unwrap_or(t));
                self.is_near(item, target, scene)
            }
            5 => {
                let met = has(run::TIME_SET)
                    && (item.flags & condition_flags::EXACT_SPEED == 0
                        || item.value == self.time_scale);
                if met {
                    self.flags &= !run::TIME_SET;
                }
                met
            }
            6 => !has(run::HAS_HIT),
            7 => {
                self.next_on_state = usize::try_from(item.next).ok();
                false
            }
            8 => self.owner_condition(item.flags, scene),
            9 if !waits => self.is_near(item, Some(self.owner), scene),
            10 => has(run::HIT_LANDED),
            11 => has(run::HIT_GUARDED),
            _ => false,
        };
        if !met {
            return false;
        }
        if item.flags & condition_flags::KEEP_ENTRY == 0 {
            self.change_entry(item.next);
        }
        if item.flags & condition_flags::KEEP_FRAME == 0 {
            let step = match self.frame - self.prev_frame {
                0 => FRAME,
                step => step,
            };
            self.frame = i32::from(item.frame) << 16;
            self.prev_frame = (self.frame - step).max(self.frame - FRAME);
            self.loops = 0;
        }
        if item.flags & condition_flags::SECOND_LIST != 0 {
            self.in_list = false;
        }
        true
    }

    fn is_near(&self, item: &BsaCondition, whom: Option<usize>, scene: &mut Scene<'_>) -> bool {
        let Some(whom) = whom else {
            return false;
        };
        let feet = scene.world.fighters[whom].feet();
        let met = feet.distance(self.position) <= item.value;
        if met && item.flags & condition_flags::MARK_OWNER != 0 {
            scene.world.fighters[self.owner].shooting.near = true;
        }
        met
    }

    fn owner_condition(&self, flags: u16, scene: &Scene<'_>) -> bool {
        use condition_flags::*;
        let owner = &scene.world.fighters[self.owner];
        let asks = |flag| flags & flag != 0;
        (asks(OWNER_DAMAGED) && owner.state.id.is_damage_state())
            || (asks(OWNER_STATE_15)
                && matches!(
                    owner.state.id,
                    MobStateId::DamageGuard | MobStateId::GuardBreak
                ))
            || (asks(OWNER_KO) && owner.is_exhausted())
            || (asks(OWNER_VF62) && owner.stats.ko)
            || (asks(OWNER_NO_SHOT)
                && (!(0..=8).contains(&self.skill_slot)
                    || !scene.listed.contains(&(self.owner, self.skill_slot))))
    }

    fn run_moves(&mut self, world: &mut BattleWorld) {
        if self.loops > 0 {
            return;
        }
        let bank = Arc::clone(&self.bank);
        let Some(entry) = bank.bsa.entry(self.entry) else {
            return;
        };
        for m in entry.moves() {
            if self.is_due(m.frames.first, m.frames.last, true) {
                self.run_move(&m.item, world);
            }
        }
    }

    /// `BsaRunner::RunMove`.
    fn run_move(&mut self, item: &BsaMove, world: &mut BattleWorld) {
        use move_flags::*;
        let has = |flag| item.flags & flag != 0;
        if has(RETURN) {
            self.turn_angle = item.speed;
            self.turn_rate = Vec3::from(item.turn_rate);
            self.turn_at_once = true;
            self.flags |= run::RETURNING;
            self.node = item.node.wrapping_sub(1);
            return;
        }
        if has(REFRESH_TARGET) {
            self.target = world.lock_target_of(self.owner);
        }
        if has(HOMING_START) {
            self.turn_angle = item.speed;
            self.turn_rate = Vec3::from(item.turn_rate);
            self.flags |= run::HOMING;
            self.node = item.node.wrapping_sub(1);
            return;
        }
        if has(HOMING_END) {
            self.turn_rate = Vec3::ZERO;
            self.flags &= !run::HOMING;
            return;
        }
        if has(SPEED_SET) || has(SPEED_CLEAR) {
            return;
        }
        let mut way = self.direction;
        let [x, y, z] = item.dir;
        if has(DIR_STAGE) {
            way = Vec3::new(x, y, z);
        }
        if has(DIR_SHOT) {
            way = self.axes * Vec3::new(-x, y, -z);
        }
        if has(DIR_OWNER) {
            way = world.fighters[self.owner].forward();
        }
        if has(SPREAD_BY_DISTANCE | SPREAD) {
            way = self.spread(item, world);
        }
        if has(LOOK_START) {
            self.look_rate = item.speed;
            self.flags |= run::LOOKING;
            self.node = item.node.wrapping_sub(1);
        }
        if has(LOOK_END) {
            self.flags &= !run::LOOKING;
        }
        way *= item.speed;
        match item.mode {
            0 => self.velocity = way,
            1 => self.velocity += way,
            2 => self.acceleration = way,
            3 => self.acceleration += way,
            4 => {
                self.velocity = Vec3::ZERO;
                self.acceleration = Vec3::ZERO;
            }
            _ => {}
        }
    }

    /// A direction off its own by an angle that chance picks.
    fn spread(&self, item: &BsaMove, world: &mut BattleWorld) -> Vec3 {
        let mut rate = 1.0;
        if item.flags & move_flags::SPREAD_BY_DISTANCE != 0 {
            let (far, near) = (item.far_distance, item.near_distance);
            rate = match world.lock_target_of(self.owner) {
                Some(t) if far > near => {
                    let away = world.fighters[t].feet().distance(self.position);
                    (away.min(far).max(near) - near) / (far - near)
                }
                _ => 0.0,
            };
        }
        let most = item.max_angle.to_radians() * rate;
        let least = item.min_angle.to_radians() * rate;
        let random = &mut world.rng;
        let mut percent = || (random.next_u32() % 100) as f32 * 0.01;
        let mut angle = percent() * (most - least) + least;
        let share = percent();
        let mut x = share * angle;
        if random.next_u32() & 1 == 0 {
            angle = -angle;
        }
        let y = (1.0 - share) * angle;
        if item.flags & move_flags::SPREAD != 0 && random.next_u32().is_multiple_of(2) {
            x = -x;
        }
        self.axes * euler(x, y, 0.0) * Vec3::NEG_Z
    }

    fn sound(&self, cue: SoundCue) -> ShotSound {
        ShotSound {
            shot: self.id,
            owner: self.owner,
            skill_slot: self.skill_slot,
            cue,
        }
    }

    /// The items of `PostTick` that hit nothing.
    fn run_effects(&mut self, scene: &mut Scene<'_>) {
        let bank = Arc::clone(&self.bank);
        let Some(entry) = bank.bsa.entry(self.entry) else {
            return;
        };
        let first_run = self.loops <= 0;
        for section in &entry.sections {
            match section {
                BsaItems::EffectStart(items) if first_run => {
                    for e in items
                        .iter()
                        .filter(|e| self.is_due(e.frames.first, e.frames.last, true))
                        .map(|e| &e.item)
                    {
                        const ON_FIGHTER: u32 = 0x100;
                        let from = if e.node >= 0 {
                            self.position
                        } else {
                            self.prev_position
                        };
                        scene.world.shot_events.push(ShotEvent::EffectStart {
                            shot: self.id,
                            effect: ShotEffect {
                                bank: e.bank,
                                package_id: e.package_id,
                                effect_id: e.effect_id,
                                position: from + Vec3::from(e.offset),
                                direction: self.prev_direction,
                            },
                            flags: e.flags,
                            on_fighter: e.flags & ON_FIGHTER != 0,
                        });
                    }
                }
                BsaItems::Sound(items) if first_run => {
                    for e in items
                        .iter()
                        .filter(|e| self.is_due(e.frames.first, e.frames.last, true))
                    {
                        scene.world.shot_sounds.push(self.sound(SoundCue::Item {
                            bank: e.item.bank,
                            cue: e.item.cue,
                            flags: e.item.flags,
                        }));
                    }
                }
                BsaItems::EffectHold(items) => {
                    for e in items
                        .iter()
                        .filter(|e| self.is_due(e.frames.first, e.frames.last, false))
                    {
                        let (hold, frames) = e.item.hold();
                        scene.world.shot_events.push(ShotEvent::EffectHold {
                            shot: self.id,
                            bank: e.item.bank,
                            package_id: e.item.package_id,
                            effect_id: e.item.effect_id,
                            hold,
                            frames,
                        });
                    }
                }
                BsaItems::Hp(items) => {
                    for e in items {
                        if self.is_due(e.frames.first, e.frames.last, false) {
                            self.run_hp(&e.item);
                        }
                    }
                }
                BsaItems::Level(items) => {
                    for l in items
                        .iter()
                        .filter(|l| self.is_due(l.frames.first, l.frames.last, true))
                        .map(|l| &l.item)
                    {
                        let owner = &mut scene.world.fighters[self.owner];
                        owner.skill_levels.change(LevelChange {
                            number: i32::from(l.id),
                            category: i32::from(l.kind),
                            amount: (l.clear == 0).then_some(i32::from(l.amount)),
                        });
                    }
                }
                BsaItems::Time(items) => {
                    for t in items
                        .iter()
                        .filter(|t| self.is_due(t.frames.first, t.frames.last, true))
                        .map(|t| &t.item)
                    {
                        scene.times.push(TimeChange {
                            owner: self.owner,
                            time: ShotTime {
                                bank: Some((t.category, t.id)),
                                scale: t.scale,
                                duration: t.duration,
                                by_speed: t.mode >= 1,
                            },
                        });
                    }
                }
                // `BsaRunner::RunReflect`.
                BsaItems::Reflect(items) => {
                    for r in items
                        .iter()
                        .filter(|r| self.is_due(r.frames.first, r.frames.last, true))
                        .map(|r| &r.item)
                    {
                        let barrier = &mut scene.world.fighters[self.owner].statuses.barrier;
                        match r.mode {
                            0 => {
                                let old = barrier.replace(Barrier::new(&bank, r));
                                scene.times.extend(old.map(|b| TimeChange {
                                    owner: self.owner,
                                    time: b.fall(),
                                }));
                            }
                            1 => *barrier = None,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// `BsaRunner::RunHp`.
    fn run_hp(&mut self, item: &BsaHp) {
        const ADD: u32 = 1;
        const LIMIT: u32 = 2;
        const PERCENT: u32 = 4;
        if !self.has_hp() {
            return;
        }
        let mut value = item.value;
        if item.flags & PERCENT != 0 {
            value *= 0.01 * self.max_hp;
        }
        if item.flags & LIMIT != 0 {
            if item.flags & ADD != 0 {
                value += self.max_hp;
            }
            self.max_hp = if value > 0.0 { value } else { 1.0 };
        } else {
            if item.flags & ADD != 0 {
                value += self.hp;
            }
            self.hp = if value < 0.0 {
                1.0
            } else {
                value.min(self.max_hp)
            };
        }
    }

    /// `BsaRunner::GetItemShape`.
    fn shape_of(&mut self, v: &BsaVolume) -> HitShape {
        self.flags &= !run::BEAM;
        let axes = if v.flags & volume_flags::NO_TURN != 0 {
            Mat3::IDENTITY
        } else {
            self.axes
        };
        let center = self.position + axes * Vec3::from(v.offset);
        match v.shape {
            BsaShape::Sphere { radius } => {
                self.radius = radius;
                HitShape::Capsule {
                    center,
                    a: center,
                    b: center,
                    radius,
                }
            }
            BsaShape::Capsule { radius, from, to } => {
                self.radius = radius;
                let (from, to) = if v.flags & volume_flags::FROM_START != 0 {
                    self.flags |= run::BEAM;
                    let length = self.position.distance(self.base) - radius * 0.5;
                    (Vec3::ZERO, Vec3::new(0.0, 0.0, length))
                } else {
                    (Vec3::from(from), Vec3::from(to))
                };
                HitShape::Capsule {
                    center,
                    a: center + axes * from,
                    b: center + axes * to,
                    radius,
                }
            }
            BsaShape::Box { half_size, angles } => {
                self.radius = half_size[1];
                HitShape::Box {
                    center,
                    half: Vec3::from(half_size),
                    axes: axes * euler(angles[0], angles[1], angles[2]),
                }
            }
            BsaShape::Unknown(_) => HitShape::Capsule {
                center,
                a: center,
                b: center,
                radius: 0.0,
            },
        }
    }

    /// `BsaRunner::RunHit` and `RunClash`: this tick's volumes.
    fn run_volumes(&mut self, index: usize, scene: &mut Scene<'_>) {
        if self.flags & run::THROWN_OFF != 0 {
            return;
        }
        let bank = Arc::clone(&self.bank);
        let Some(entry) = bank.bsa.entry(self.entry) else {
            return;
        };
        let team = scene.world.fighters[self.owner].team;
        let beta = |team: Team| u8::from(team.is_rival()) * 2;
        for (i, h) in entry.hits().iter().enumerate() {
            if !self.is_due(h.frames.first, h.frames.last, false) || !self.has_hits_left(&h.item) {
                continue;
            }
            let item = h.item;
            let last = &mut scene.world.last_hit_id;
            let mut alloc = || BattleWorld::alloc_hit_id(last);
            let other = item.volume.flags & volume_flags::OTHER_SIDE != 0;
            let layer = layer::SHOT_ALPHA + (beta(team) ^ (u8::from(other) * 2));
            let volume = if item.volume.flags & volume_flags::HITS_ALL != 0 {
                (alloc(), VolumeKind::HitAll(item))
            } else {
                let shape = self.shape_of(&item.volume);
                let only_target = (item.target_flags & BsaHit::TARGET_ONLY != 0)
                    .then(|| self.target.map_or(NO_TARGET, |t| t as i16));
                (
                    *self.hit_ids.entry(i as u16).or_insert_with(alloc),
                    VolumeKind::Hit {
                        item,
                        shape,
                        only_target,
                    },
                )
            };
            scene.volumes.push(ShotVolume {
                shot: index,
                owner: self.owner,
                item: i,
                hit_id: volume.0,
                layer,
                kind: volume.1,
            });
        }
        if self.flags & run::USED_UP != 0 {
            return;
        }
        for (i, c) in entry.clashes().iter().enumerate() {
            if !self.is_due(c.frames.first, c.frames.last, false) {
                continue;
            }
            let shape = self.shape_of(&c.item.volume);
            let last = &mut scene.world.last_hit_id;
            scene.volumes.push(ShotVolume {
                shot: index,
                owner: self.owner,
                item: i,
                hit_id: *self
                    .clash_ids
                    .entry(i as u16)
                    .or_insert_with(|| BattleWorld::alloc_hit_id(last)),
                layer: layer::SHOT_BODY_ALPHA + beta(team),
                kind: VolumeKind::Clash {
                    item: c.item,
                    shape,
                },
            });
        }
    }

    fn attribute(&self, item: &BsaHit) -> Option<&Attribute> {
        self.attributes.get(usize::try_from(item.attribute).ok()?)
    }

    fn has_hits_left(&self, item: &BsaHit) -> bool {
        item.hits <= 0
            || self
                .attribute(item)
                .is_none_or(|a| i32::from(item.hits) > a.current)
    }

    /// `BsaRunner::GetDamageId`: the BDM entry of the next hit.
    pub(crate) fn damage_id(&self, item: &BsaHit) -> i32 {
        let id = match self.attribute(item) {
            Some(a) if item.last_damage >= 0 && i32::from(item.hits) == a.current + 1 => {
                item.last_damage
            }
            Some(a) if item.next_damage >= 0 && a.current > 0 => item.next_damage,
            _ => item.damage,
        };
        i32::from(id)
    }

    // ------------------------------------------------------------------
    // Contacts
    // ------------------------------------------------------------------

    /// The end of `BsaRunner::HandleHit`: the contact counts. `point` is where
    /// the shot touched what it met.
    fn count_contact(&mut self, item: &BsaHit, point: Vec3, against_just_guard: bool) {
        let Some(stop) = self.bank.bdm.as_ref().map(|b| {
            b.find(self.damage_id(item))
                .map(|e| e.sub_entries[0].hit_stop)
        }) else {
            return;
        };
        if let Some(stop) = stop
            && !against_just_guard
        {
            self.wait = i32::from(stop) << 16;
        }
        if self.entry_flags & entry_flags::NO_CONTACT_SNAP == 0 {
            let to_hit = point - self.prev_position;
            let to_end = self.position - self.prev_position;
            if to_hit.dot(to_end) > 0.0 {
                let rate = (to_hit.length() / to_end.length()).clamp(0.0, 1.0);
                self.contact_rate = self.contact_rate.max(rate);
            }
        }
        self.flags |= run::HAS_HIT;
    }

    pub(crate) fn mark_attribute(&mut self, item: &BsaHit) {
        let slot = usize::try_from(item.attribute).ok();
        if let Some(a) = slot.and_then(|i| self.attributes.get_mut(i)) {
            a.contact = true;
        }
    }

    /// `HandleHit` against a fighter's body.
    pub(crate) fn on_body(&mut self, item: &BsaHit, victim: &Fighter, side: usize, point: Vec3) {
        if victim.is_invincible() {
            return;
        }
        let armor = victim.armor();
        if self.entry_flags & entry_flags::NO_CONTACT_SNAP != 0 && matches!(armor, Some(6 | 7)) {
            self.flags |= run::OVER;
            return;
        }
        if matches!(armor, Some(0xe | 0x14 | 0x15 | 0x19)) {
            let entry = self
                .bank
                .bdm
                .as_ref()
                .and_then(|b| b.find(self.damage_id(item)));
            if entry.is_none_or(|e| e.sub_entries[side].flags & hit_flags::HITS_ARMOR == 0) {
                return;
            }
        }
        let barrier = victim.statuses.barrier;
        if barrier.is_some_and(|b| b.ends(item.power, self.skill_slot)) {
            if self.attribute(item).is_none_or(|a| !a.contact) {
                self.finish_entry();
            }
            // Counts as a hit of the entry that follows, so that the blast of a
            // ball does not get through.
            self.mark_attribute(item);
            return;
        }
        self.count_contact(item, point, victim.state.id == MobStateId::JustGuard);
        self.mark_attribute(item);
    }

    /// `HandleHit` against another shot, of strength `other`. `damage` is what
    /// that one's hit takes from the strength of this one, if it has any.
    pub(crate) fn on_shot(
        &mut self,
        item: &BsaHit,
        other: &BsaHit,
        other_deflected: bool,
        damage: f32,
        point: Vec3,
    ) {
        self.count_contact(item, point, false);
        if item.attribute < 0 {
            return;
        }
        self.lose_hp(damage);
        // The stronger one goes on. Two equal ones pass each other once one of
        // them was deflected.
        if item.power > other.power
            || (item.power == other.power && (self.deflected || other_deflected))
        {
            self.lost_to_shot = None;
            return;
        }
        // The strongest ones leave no clash with a weaker shot.
        const NO_CLASH: i16 = 1500;
        let swept_away = item.power < other.power && other.power >= NO_CLASH;
        self.lost_to_shot = (!swept_away).then_some((item.power, point));
        self.flags |= run::LOST;
        self.mark_attribute(item);
    }

    /// `HandleHit` against an action that erases shots.
    pub(crate) fn on_eraser(&mut self, item: &BsaHit, power: i16) {
        if power >= item.power {
            self.finish_entry();
        }
    }

    /// `HandleHit` against an action that absorbs shots. The ki that its
    /// fighter gets, once per shot.
    pub(crate) fn on_absorber(&mut self, item: &BsaHit, power: i16) -> Option<f32> {
        if power < item.power {
            return None;
        }
        if self.entry_flags & entry_flags::NOT_ABSORBED == 0 {
            self.finish_entry();
        }
        if std::mem::replace(&mut self.absorbed, true) {
            return None;
        }
        let entry = self.bank.bdm.as_ref()?.find(i32::from(item.last_damage))?;
        Some(f32::from(entry.sub_entries[1].damage_amount))
    }

    /// `Shot::Actor::vf25`.
    pub(crate) fn lose_hp(&mut self, damage: f32) {
        if !self.has_hp() || self.hp <= 0.0 {
            return;
        }
        self.hp -= damage;
        if self.hp <= 0.0 {
            self.set_time_scale(0.0, 0.0);
        }
    }

    /// What one of its hits takes from another shot.
    pub(crate) fn clash_damage(&self, item: &BsaHit) -> f32 {
        let entry = self
            .bank
            .bdm
            .as_ref()
            .and_then(|b| b.find(self.damage_id(item)));
        entry.map_or(0.0, |e| {
            f32::from(e.sub_entries[0].damage_amount) * self.attack * 0.01
        })
    }

    pub(crate) fn is_deflected(&self) -> bool {
        self.deflected
    }

    /// `BsaRunner::OnHitReaction`: what became of a hit.
    pub(crate) fn on_hit_reaction(&mut self, guarded: bool) {
        if self.flags & run::HAS_HIT != 0 {
            self.flags |= if guarded {
                run::HIT_GUARDED
            } else {
                run::HIT_LANDED
            };
        }
    }
}

/// Stage layers that a shot meets: the row `CheckWaterSurface` of the filter
/// table, without the water.
fn stops_shots(layer: u32) -> bool {
    matches!(
        layer,
        stage_layer::GROUND
            | stage_layer::WALL
            | stage_layer::BG_OBJECT
            | stage_layer::BG_OBJECT_BIG
    )
}

impl HitShape {
    /// The shape as something to be hit. A box becomes a capsule along its
    /// longest side; the files have hardly any.
    pub(crate) fn as_part(&self) -> BodyPart {
        let (a, b, radius) = match *self {
            Self::Capsule { a, b, radius, .. } => (a, b, radius),
            Self::Box { center, half, axes } => {
                let long = half.max_position();
                let radius = (half.element_sum() - half[long]) * 0.5;
                let way = axes.col(long) * (half[long] - radius).max(0.0);
                (center - way, center + way, radius)
            }
        };
        BodyPart {
            a,
            b,
            radius,
            priority: 0,
        }
    }
}

impl Fighter {
    /// BAC type 0x09 (`MobAction::vf15`): asks for the shot, which starts once
    /// all fighters have moved.
    pub(crate) fn request_shot(&mut self, item: &BacProjectile) {
        if self.mob_action.replay_count() > 0 && item.flags & projectile_flags::ON_REPLAY == 0 {
            return;
        }
        self.shooting.requests.push(ShotRequest {
            item: *item,
            skill_slot: self.mob_action.active_skill_slot(),
            is_charged: self.fires_charged_ki_blast(),
        });
    }

    /// `Mob::GetCenterPos`: the chest.
    pub fn center(&self) -> Vec3 {
        if self.mob_action.slot_transform(SLOT_CHEST).is_some() {
            self.slot_world(SLOT_CHEST).0
        } else {
            self.feet() + Vec3::Y * self.body.height * 0.5
        }
    }

    /// Stamina broken and none left.
    fn is_exhausted(&self) -> bool {
        self.stats.is_stamina_broken() && self.stamina <= 1.0
    }
}

impl BattleWorld {
    /// `Shot::Manager`: starts the shots that the actions asked for, runs all
    /// of them and returns their volumes, and those that lost to another shot.
    pub(crate) fn update_shots(&mut self) -> (Vec<ShotVolume>, Vec<LostShot>) {
        self.shot_events.clear();
        self.shot_sounds.clear();
        for owner in 0..self.fighters.len() {
            for time in std::mem::take(&mut self.fighters[owner].shooting.times) {
                TimeChange { owner, time }.apply(&mut self.shots);
            }
            for request in std::mem::take(&mut self.fighters[owner].shooting.requests) {
                self.start_shots(owner, &request);
            }
        }
        let mut shots = std::mem::take(&mut self.shots);
        let terrain = Arc::clone(&self.terrain);
        let listed = shots
            .iter()
            .filter(|s| s.in_list && !s.is_over())
            .map(|s| (s.owner, s.skill_slot))
            .collect();
        let mut scene = Scene {
            world: self,
            terrain,
            listed,
            volumes: Vec::new(),
            times: Vec::new(),
            lost: Vec::new(),
        };
        // The ones that went away in the last tick.
        let events = &mut scene.world.shot_events;
        let sounds = &mut scene.world.shot_sounds;
        shots.retain(|s| {
            if s.is_over() {
                events.push(ShotEvent::Over { shot: s.id });
                sounds.push(s.sound(SoundCue::Over));
            }
            !s.is_over()
        });
        for i in 0..shots.len() {
            shots[i].tick(i, &mut scene);
            for change in std::mem::take(&mut scene.times) {
                change.apply(&mut shots);
            }
        }
        let (volumes, lost) = (scene.volumes, scene.lost);
        self.shots = shots;
        for (i, f) in self.fighters.iter_mut().enumerate() {
            let own = |s: &&Shot| s.owner == i && !s.is_over();
            f.shooting.live.clear();
            f.shooting
                .live
                .extend(self.shots.iter().filter(own).map(|s| LiveShot {
                    skill_slot: s.skill_slot,
                    entry: s.entry,
                    in_list: s.in_list,
                }));
        }
        (volumes, lost)
    }

    /// The item part of `MobAction::vf15`.
    fn start_shots(&mut self, owner: usize, request: &ShotRequest) {
        let item = &request.item;
        let f = &self.fighters[owner];
        let Some(bank) = f.mob_action.active_bac().shot_bank(item).cloned() else {
            return;
        };
        if item.flags & projectile_flags::FOR_EACH != 0 {
            for target in (0..self.fighters.len()).filter(|&t| t != owner) {
                self.start_shot(owner, Some(target), request, &bank);
            }
            return;
        }
        let target = self.lock_target_of(owner);
        if !self.start_shot(owner, target, request, &bank) {
            return;
        }
        let active = self.shots_of(owner, &bank).count();
        if item.flags & projectile_flags::IN_SLOT != 0
            && (item.max_active == 0 || active >= usize::from(item.max_active))
            && let Some(shot) = self.shots.last_mut()
        {
            shot.in_list = true;
        }
    }

    fn shots_of<'a>(
        &'a self,
        owner: usize,
        bank: &'a ShotBank,
    ) -> impl Iterator<Item = usize> + 'a {
        let mine = move |s: &Shot| s.owner == owner && *s.bank == *bank && !s.is_over();
        (0..self.shots.len()).filter(move |&i| mine(&self.shots[i]))
    }

    fn start_shot(
        &mut self,
        owner: usize,
        target: Option<usize>,
        request: &ShotRequest,
        bank: &Arc<ShotBank>,
    ) -> bool {
        let item = request.item;
        let Some((id, entry)) = usize::try_from(item.bsa_entry)
            .ok()
            .and_then(|id| Some((id, bank.bsa.entry(id)?)))
        else {
            return false;
        };
        let start = Vec3::from(entry.offset);
        let max = match item.max_per_owner {
            0 => DEFAULT_MAX,
            n => usize::from(n),
        };
        // The oldest one makes room.
        if self.shots_of(owner, bank).count() >= max {
            let oldest = self.shots_of(owner, bank).next();
            if let Some(i) = oldest {
                self.shots[i].finish_entry();
            }
        }
        let mut shot = Shot::new(
            self.alloc_shot_id(),
            Arc::clone(bank),
            id,
            owner,
            target,
            &self.fighters[owner],
        );
        shot.skill_slot = request.skill_slot;
        shot.is_charged = request.is_charged;
        shot.base = start;
        shot.spawn = Some(item);
        if item.flags & projectile_flags::HAS_HP != 0 && item.hp_or_lead > 0.0 {
            shot.hp = item.hp_or_lead;
            shot.max_hp = item.hp_or_lead;
        }
        self.shots.push(shot);
        true
    }

    fn alloc_shot_id(&mut self) -> u32 {
        self.last_shot_id = self.last_shot_id.wrapping_add(1);
        self.last_shot_id
    }

    /// `BsaRunner::HandleClash`: the body of shot `index` has met an attack or
    /// a special volume (`hit_layer`) of the fighter `by`. `damage` is what an
    /// attack takes from its strength.
    pub(crate) fn clash_with_action(
        &mut self,
        index: usize,
        item: &BsaClash,
        by: usize,
        hit_layer: u8,
        damage: f32,
        point: Vec3,
    ) {
        const DEFLECT_EFFECT: ShotEffect = ShotEffect {
            bank: 0,
            package_id: 2,
            effect_id: 11,
            position: Vec3::ZERO,
            direction: Vec3::ZERO,
        };
        let owner = self.shots[index].owner;
        let from = &self.fighters[by];
        let way = (self.fighters[owner].position - from.position).normalize_or_zero();
        let shot = self.shots[index].id;
        let bdm = self.shots[index].bank.bdm.as_ref();
        if let Some(entry) = bdm.and_then(|b| b.find(i32::from(item.damage))) {
            for e in entry.sub_entries[5]
                .hit_effects()
                .iter()
                .filter(|e| e.effect_id >= 0)
            {
                let effect = ShotEffect::from((e, point, way));
                self.shot_events.push(ShotEvent::Contact {
                    shot,
                    effect,
                    surface: None,
                });
            }
        }
        let kind = hit_layer & !1;
        if matches!(hit_layer, layer::ATTACK_ALPHA | layer::ATTACK_BETA) {
            self.shots[index].lose_hp(damage);
        }
        if item.power >= UNSTOPPABLE {
            return;
        }
        let (mut back, mut off) = (false, kind == layer::REFLECT_SHOT);
        if kind == layer::BOUNCE_SHOT {
            // The guard's move does not send the same shot back twice.
            off = self.shots[index].deflected && from.mob_action.action_id() == DEFLECT_ACTION;
            back = !off;
        }
        if back {
            self.send_back(index, by, point);
        } else if off {
            // Up and around the way of the contact, at half speed.
            let up = self.rng.next_f32() * 1.5 - 0.5;
            let side = (1.0 - up * up).max(0.0).sqrt();
            let (s, c) = math::sin_cos(self.rng.next_f32() * PI * 2.0);
            let off = turn_between(Vec3::Y, way) * Vec3::new(c * side, up, s * side);
            let shot = &mut self.shots[index];
            shot.acceleration = shot.velocity * 2.0;
            shot.velocity = off * shot.velocity.length() * 0.5;
            shot.flags |= run::THROWN_OFF;
        }
        if back || off {
            self.shot_events.push(ShotEvent::Contact {
                shot,
                effect: ShotEffect {
                    position: point,
                    direction: way,
                    ..DEFLECT_EFFECT
                },
                surface: None,
            });
        }
        if kind == layer::COUNTER_SHOT {
            self.shots[index].flags |= run::OVER;
            self.fighters[by].shooting.caught = true;
        }
    }

    /// Ends shot `index` and starts the same one for the fighter `by`, at the
    /// one who fired it.
    fn send_back(&mut self, index: usize, by: usize, point: Vec3) {
        let id = self.alloc_shot_id();
        let old = &mut self.shots[index];
        old.flags |= run::OVER;
        old.deflected = true;
        let (bank, entry, owner) = (Arc::clone(&old.bank), old.entry, old.owner);
        let way = (self.fighters[owner].feet() - point).normalize_or(Vec3::NEG_Z);
        let start = bank
            .bsa
            .entry(entry)
            .map_or(Vec3::ZERO, |e| Vec3::from(e.offset));
        let target = self.lock_target_of(by);
        let mut shot = Shot::new(id, bank, entry, by, target, &self.fighters[by]);
        shot.base = point + start;
        shot.direction = way;
        shot.deflected = true;
        self.shots.push(shot);
    }
}

impl TimeChange {
    /// `Shot::Runtime::SetTimeScale` and `SetSpeedScale`.
    fn apply(&self, shots: &mut [Shot]) {
        let ShotTime {
            bank,
            scale,
            duration,
            by_speed,
        } = self.time;
        let item = bank.map(|(category, skill_id)| BacProjectile {
            category: category as i8,
            skill_id,
            ..Default::default()
        });
        let mine = |s: &Shot| s.owner == self.owner && item.as_ref().is_none_or(|i| s.bank.has(i));
        let best = shots
            .iter()
            .filter(|s| mine(s))
            .map(|s| s.speed_metric(scale))
            .fold(0.0, f32::max);
        for s in shots.iter_mut().filter(|s| mine(s)) {
            if !by_speed || s.speed_metric(scale) == best {
                s.set_time_scale(scale, duration);
            }
        }
    }
}

impl Checksum for Shooting {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            requests,
            // Always taken by now.
            times: _,
            links,
            live,
            after,
            near,
            caught,
            met_ground,
            ready,
            ready_count,
        } = self;
        for r in requests {
            hash_spawn(&Some(r.item), h);
            r.skill_slot.checksum(h);
            r.is_charged.checksum(h);
        }
        links.checksum(h);
        live.len().checksum(h);
        for LiveShot {
            skill_slot,
            entry,
            in_list,
        } in live
        {
            skill_slot.checksum(h);
            entry.checksum(h);
            in_list.checksum(h);
        }
        after.is_some().checksum(h);
        if let Some(after) = after {
            let ActionAfterShots {
                action,
                skill_slot,
                delay,
                waited,
            } = after;
            action.checksum(h);
            skill_slot.checksum(h);
            delay.checksum(h);
            waited.checksum(h);
        }
        near.checksum(h);
        caught.checksum(h);
        met_ground.checksum(h);
        ready.checksum(h);
        ready_count.checksum(h);
    }
}

impl Checksum for ShotEffect {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            bank,
            package_id,
            effect_id,
            position,
            direction,
        } = self;
        bank.checksum(h);
        package_id.checksum(h);
        effect_id.checksum(h);
        position.checksum(h);
        direction.checksum(h);
    }
}

impl Checksum for ShotEvent {
    fn checksum(&self, h: &mut StateHasher) {
        match self {
            Self::EffectStart {
                shot,
                effect,
                flags,
                on_fighter,
            } => {
                0u8.checksum(h);
                shot.checksum(h);
                effect.checksum(h);
                flags.checksum(h);
                on_fighter.checksum(h);
            }
            Self::EffectHold {
                shot,
                bank,
                package_id,
                effect_id,
                hold,
                frames,
            } => {
                1u8.checksum(h);
                shot.checksum(h);
                bank.checksum(h);
                package_id.checksum(h);
                effect_id.checksum(h);
                hold.checksum(h);
                frames.checksum(h);
            }
            Self::Contact {
                shot,
                effect,
                surface,
            } => {
                2u8.checksum(h);
                shot.checksum(h);
                effect.checksum(h);
                surface.checksum(h);
            }
            Self::Over { shot } => {
                3u8.checksum(h);
                shot.checksum(h);
            }
        }
    }
}

fn hash_axes(m: &Mat3, h: &mut StateHasher) {
    m.x_axis.checksum(h);
    m.y_axis.checksum(h);
    m.z_axis.checksum(h);
}

/// The item is static data; its place in it tells it apart.
fn hash_spawn(item: &Option<BacProjectile>, h: &mut StateHasher) {
    let Some(i) = item else {
        return 0u8.checksum(h);
    };
    i.category.checksum(h);
    i.skill_id.checksum(h);
    i.bsa_entry.checksum(h);
    i.bone.checksum(h);
    i.hdr.start_time.checksum(h);
}

impl Checksum for Shot {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            bank,
            owner,
            target,
            entry,
            skill_slot,
            is_charged,
            in_list,
            spawn,
            pending,
            delay,
            offset,
            flags,
            entry_flags,
            frame,
            prev_frame,
            loops,
            wait,
            rest,
            time_scale,
            position,
            prev_position,
            base,
            direction,
            prev_direction,
            velocity,
            acceleration,
            up,
            axes,
            attach,
            turn_angle,
            turn_rate,
            turn_at_once,
            node,
            look_rate,
            radius,
            last_contact,
            contact_rate,
            attributes,
            hit_ids,
            clash_ids,
            hp,
            max_hp,
            next_on_state,
            owner_state,
            attack,
            deflected,
            absorbed,
            lost_to_shot,
        } = self;
        id.checksum(h);
        bank.checksum(h);
        owner.checksum(h);
        target.checksum(h);
        entry.checksum(h);
        skill_slot.checksum(h);
        is_charged.checksum(h);
        in_list.checksum(h);
        hash_spawn(spawn, h);
        pending.checksum(h);
        delay.checksum(h);
        offset.checksum(h);
        flags.checksum(h);
        entry_flags.checksum(h);
        frame.checksum(h);
        prev_frame.checksum(h);
        loops.checksum(h);
        wait.checksum(h);
        rest.checksum(h);
        time_scale.checksum(h);
        position.checksum(h);
        prev_position.checksum(h);
        base.checksum(h);
        direction.checksum(h);
        prev_direction.checksum(h);
        velocity.checksum(h);
        acceleration.checksum(h);
        up.checksum(h);
        hash_axes(axes, h);
        attach.0.checksum(h);
        hash_axes(&attach.1, h);
        turn_angle.checksum(h);
        turn_rate.checksum(h);
        turn_at_once.checksum(h);
        node.checksum(h);
        look_rate.checksum(h);
        radius.checksum(h);
        last_contact.checksum(h);
        contact_rate.checksum(h);
        for a in attributes {
            a.current.checksum(h);
            a.max.checksum(h);
            a.contact.checksum(h);
        }
        hit_ids.checksum(h);
        clash_ids.checksum(h);
        hp.checksum(h);
        max_hp.checksum(h);
        next_on_state.checksum(h);
        (*owner_state as i32).checksum(h);
        attack.checksum(h);
        deflected.checksum(h);
        absorbed.checksum(h);
        lost_to_shot.is_some().checksum(h);
        if let Some((power, point)) = lost_to_shot {
            power.checksum(h);
            point.checksum(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::StageMesh;
    use toki_formats::bac::{BacFile, BacFunction, BacHitbox, BacItemHeader, BacTypeItems};
    use toki_formats::bsa::{BsaCondition, BsaFrames, BsaReflect, Timed};

    use super::*;
    use crate::hit::{BdmBank, item_flags};
    use crate::mob_action::{BacSet, slot};
    use crate::scenario::{demo_bac, demo_bac_set, demo_bsa, demo_shot};
    use crate::{FIGHTER_HALF_HEIGHT, PlayerInput};

    const BALL: usize = 50;
    const BEAM: usize = 60;
    /// Has a hitbox and nothing else.
    const PLAIN: usize = 10;

    fn first_hitbox(bac: &mut BacFile, action: usize) -> &mut BacHitbox {
        bac.entries[action]
            .types
            .iter_mut()
            .find_map(|t| match t {
                BacTypeItems::Hitbox(items) => Some(&mut items[0]),
                _ => None,
            })
            .unwrap()
    }

    fn edit_ball(bsa: &mut BsaFile, edit: impl Fn(&mut BsaHit)) {
        for section in &mut bsa.entries[demo_shot::BALL].as_mut().unwrap().sections {
            if let BsaItems::Hit(v) = section {
                v.iter_mut().for_each(|t| edit(&mut t.item));
            }
        }
    }

    /// Two fighters on the ground, `gap` apart and facing each other.
    fn duel(gap: f32, sets: [BacSet; 2]) -> BattleWorld {
        let mut w = BattleWorld::new_training_arena();
        for (i, (f, set)) in w.fighters.iter_mut().zip(sets).enumerate() {
            f.position = Vec3::new(3.0, FIGHTER_HALF_HEIGHT, -4.0 - gap * i as f32);
            f.facing = if i == 0 { Vec3::NEG_Z } else { Vec3::Z };
            f.set_bac(Arc::new(set));
        }
        w
    }

    fn act(w: &mut BattleWorld, who: usize, action: usize) {
        w.fighters[who].mob_action.start_action(action as i32);
        w.fighters[who].state.id = MobStateId::Skill;
    }

    fn ticks(w: &mut BattleWorld, n: usize) {
        for _ in 0..n {
            w.step(&[PlayerInput::default(); 2]);
        }
    }

    /// Runs until `done`, for two seconds at most.
    fn until(w: &mut BattleWorld, done: impl Fn(&BattleWorld) -> bool) {
        for _ in 0..120 {
            if done(w) {
                return;
            }
            ticks(w, 1);
        }
        panic!("did not happen: {:?}", w.shots);
    }

    #[test]
    fn a_ball_flies_to_the_target_and_blows_up() {
        let mut w = duel(10.0, [demo_bac_set(), demo_bac_set()]);
        act(&mut w, 0, BALL);
        until(&mut w, |w| !w.shots.is_empty());
        let shot = w.shots[0].clone();
        assert_eq!((shot.owner, shot.target), (0, Some(1)));
        // At arm's length in front of the chest.
        assert!((shot.position.z - -4.5).abs() < 0.1, "{}", shot.position);
        assert!(matches!(
            w.shot_events[..],
            [ShotEvent::EffectStart { shot: 1, .. }]
        ));
        let health = w.fighters[1].health;
        until(&mut w, |w| w.fighters[1].health < health);
        let hit = &w.hits[0];
        assert_eq!(
            (hit.bank, hit.shot.as_ref().unwrap().id),
            (BdmBank::Shot, 1)
        );
        // The last (and only) hit of the ball.
        assert_eq!(hit.bdm_entry_id, 52);
        assert_eq!(w.fighters[0].shooting.links, [-1]);
        // The explosion takes over, then the shot is gone.
        until(&mut w, |w| w.shots[0].entry == demo_shot::BLAST);
        until(&mut w, |w| w.shots.is_empty());
        assert!(w.shot_events.contains(&ShotEvent::Over { shot: 1 }));
    }

    /// Destruction's Concerto: Meteor places its shots behind the opponent.
    #[test]
    fn a_shot_can_start_behind_the_target() {
        let w = duel(6.0, [demo_bac_set(), demo_bac_set()]);
        let item = BacProjectile {
            position_mode: 5,
            offset: [0.0, 1.25, 3.0],
            ..Default::default()
        };
        let bank = w.fighters[0].mob_action.bac().common_shots.clone().unwrap();
        let mut shot = Shot::new(0, bank, demo_shot::BALL, 0, Some(1), &w.fighters[0]);
        shot.spawn = Some(item);
        shot.place(&w);
        let (user, foe) = (w.fighters[0].feet(), w.fighters[1].feet());
        let behind = foe + (foe - user).normalize() * 3.0 + Vec3::Y * 1.25;
        assert!(shot.position.distance(behind) < 1e-3);
    }

    #[test]
    fn homing_follows_a_target_that_moves_aside() {
        let mut w = duel(20.0, [demo_bac_set(), demo_bac_set()]);
        act(&mut w, 0, BALL);
        until(&mut w, |w| !w.shots.is_empty());
        w.fighters[1].position.x += 5.0;
        ticks(&mut w, 20);
        assert!(w.shots[0].velocity.x > 3.0, "{}", w.shots[0].velocity);
        assert!((w.shots[0].velocity.length() - 25.0).abs() < 0.1);
    }

    #[test]
    fn homing_gives_up_for_good_on_a_target_outside_its_cone() {
        let mut w = duel(20.0, [demo_bac_set(), demo_bac_set()]);
        act(&mut w, 0, BALL);
        until(&mut w, |w| !w.shots.is_empty());
        let (way, ahead) = (w.shots[0].direction, w.fighters[1].position);
        // Behind the one who threw it.
        w.fighters[1].position.z = w.fighters[0].position.z + 5.0;
        ticks(&mut w, 10);
        assert!(w.shots[0].direction.distance(way) < 1e-4);
        w.fighters[1].position = ahead + Vec3::X * 3.0;
        ticks(&mut w, 5);
        assert!(w.shots[0].direction.distance(way) < 1e-4);
    }

    #[test]
    fn aimed_without_a_target_a_shot_leaves_level() {
        let mut bac = demo_bac();
        for t in &mut bac.entries[BALL].types {
            if let BacTypeItems::Projectile(items) = t {
                items.iter_mut().for_each(|s| s.direction_mode = 1);
            }
        }
        let mut set = demo_bac_set();
        set.slots[slot::CHARA] = Some(bac);
        let mut w = duel(20.0, [set, demo_bac_set()]);
        w.fighters[0].lock_on = None;
        act(&mut w, 0, BALL);
        for _ in 0..120 {
            if !w.shots.is_empty() {
                break;
            }
            (w.fighters[0].pitch, w.fighters[0].pitch_to) = (0.5, 0.5);
            ticks(&mut w, 1);
        }
        // The ball spreads by up to five degrees.
        let way = w.shots[0].direction;
        assert!(way.y.abs() < 0.1 && way.z < -0.99, "{way}");
    }

    #[test]
    fn a_beam_reaches_back_to_its_start_and_hits_several_times() {
        let mut w = duel(6.0, [demo_bac_set(), demo_bac_set()]);
        act(&mut w, 0, BEAM);
        until(&mut w, |w| w.shots.first().is_some_and(Shot::is_beam));
        let base = w.shots[0].base;
        let mut ids = Vec::new();
        for _ in 0..90 {
            w.fighters[1].damage.invincible_frames = 0.0;
            ticks(&mut w, 1);
            ids.extend(w.hits.iter().map(|h| h.bdm_entry_id));
            if let Some(s) = w.shots.first() {
                assert_eq!(s.base, base);
            }
        }
        // First, next and last hit of four.
        assert_eq!(ids, [50, 51, 51, 52]);
    }

    /// Final Shine Attack and others: functions 0x26 and 0x10 of the action
    /// tell the beam to go on with another entry.
    #[test]
    fn an_action_sends_its_beam_on_to_another_entry() {
        const FROM: i16 = 25;
        let common = f32::from(BacProjectile::COMMON);
        for (func_type, params, changes) in [
            (0x26, [2.0, common, 0.0, 0.0, 0.0], true),
            (0x26, [2.0, 6.0, 170.0, 0.0, 0.0], false),
            (0x26, [3.0, common, 0.0, 0.0, 0.0], false),
            (0x10, [2.0, 0.0, 0.0, 0.0, 0.0], true),
        ] {
            let mut bac = demo_bac();
            let hdr = BacItemHeader {
                start_time: FROM,
                duration: 1,
                unk04: 0,
                cond_flags: 0,
            };
            bac.entries[BEAM]
                .types
                .push(BacTypeItems::Function(vec![BacFunction {
                    hdr,
                    func_type,
                    unk0a: 0,
                    params,
                }]));
            let mut bsa = demo_bsa();
            let held = BsaCondition {
                kind: 5,
                flags: 8,
                next: demo_shot::BLAST as i16,
                frame: 0,
                value: 2.0,
                metric: 0.0,
            };
            bsa.entries[demo_shot::BEAM]
                .as_mut()
                .unwrap()
                .sections
                .push(BsaItems::Condition(vec![Timed {
                    frames: BsaFrames { first: 0, last: 50 },
                    item: held,
                }]));
            let mut set = demo_bac_set();
            set.slots[slot::CHARA] = Some(bac);
            set.set_common_shots(bsa, set.common_shots.as_ref().unwrap().bdm.clone());
            let mut w = duel(60.0, [set, demo_bac_set()]);
            act(&mut w, 0, BEAM);
            until(&mut w, |w| {
                w.fighters[0].mob_action.frame() >> 16 == i32::from(FROM) - 1
            });
            assert_eq!(w.shots[0].entry, demo_shot::BEAM);
            ticks(&mut w, 3);
            let entry = w.shots[0].entry;
            assert_eq!(
                entry == demo_shot::BLAST,
                changes,
                "{func_type:#x} {params:?}"
            );
        }
    }

    /// Punisher Shield: function 0x1d names the action that follows once the
    /// listed shot has met something.
    #[test]
    fn an_action_follows_when_the_listed_shots_are_gone() {
        for (flags, delay, waits) in [
            (projectile_flags::IN_SLOT, 0.0, true),
            (projectile_flags::IN_SLOT, 10.0, true),
            (0, 0.0, false),
        ] {
            let mut bac = demo_bac();
            let hdr = BacItemHeader {
                start_time: 10,
                duration: 1,
                unk04: 0,
                cond_flags: 0,
            };
            for items in &mut bac.entries[BALL].types {
                if let BacTypeItems::Projectile(items) = items {
                    items[0].flags = flags;
                    items[0].hdr.start_time = 10;
                }
            }
            let follow = BacFunction {
                hdr,
                func_type: 0x1d,
                unk0a: 0,
                params: [PLAIN as f32, delay, 0.0, 0.0, 0.0],
            };
            let follow = BacTypeItems::Function(vec![follow]);
            bac.entries[BALL].types.push(follow);
            let mut set = demo_bac_set();
            set.slots[slot::CHARA] = Some(bac);
            let mut w = duel(60.0, [set, demo_bac_set()]);
            act(&mut w, 0, BALL);
            until(&mut w, |w| w.fighters[0].mob_action.frame() >> 16 == 16);
            let action = |w: &BattleWorld| w.fighters[0].mob_action.action_id();
            if !waits {
                assert_eq!(action(&w), PLAIN as i32);
                continue;
            }
            assert_eq!(action(&w), BALL as i32);
            w.shots.clear();
            ticks(&mut w, 2 + delay as usize);
            assert_eq!(action(&w), PLAIN as i32, "{delay}");
            // Any other action means that it does not come.
            act(&mut w, 0, BALL);
            until(&mut w, |w| w.fighters[0].shooting.after.is_some());
            w.fighters[0].start_action(PLAIN as i32);
            assert_eq!(w.fighters[0].shooting.after, None);
        }
    }

    /// "Power of Time": function 0x4e of an action, and items of a shot.
    #[test]
    fn actions_and_shots_raise_the_level_of_a_skill() {
        use crate::mob_action::SkillInfo;
        use toki_formats::bsa::BsaLevel;

        let skill = SkillInfo {
            number: 2270,
            ..SkillInfo::default()
        };
        let mut bac = demo_bac();
        let hdr = BacItemHeader {
            start_time: 1,
            duration: 3,
            unk04: 0,
            cond_flags: 0,
        };
        let function = |params| BacFunction {
            hdr,
            func_type: 0x4e,
            unk0a: 0,
            params,
        };
        let items = vec![
            function([2270.0, 0.0, 2.0, 0.0, 0.0]),
            function([2270.0, 1.0, 9.0, 0.0, 0.0]),
        ];
        bac.entries[BALL].types.push(BacTypeItems::Function(items));
        let reset = vec![function([2270.0, 0.0, 0.0, 1.0, 0.0])];
        bac.entries[PLAIN].types.push(BacTypeItems::Function(reset));
        let mut bsa = demo_bsa();
        let ball = bsa.entries[demo_shot::BALL].as_mut().unwrap();
        ball.sections.push(BsaItems::Level(vec![Timed {
            frames: BsaFrames { first: 2, last: 9 },
            item: BsaLevel {
                id: 2270,
                kind: 0,
                amount: 1,
                clear: 0,
                unk07: 0,
            },
        }]));
        let mut set = demo_bac_set();
        set.slots[slot::CHARA] = Some(bac);
        set.set_common_shots(bsa, set.common_shots.as_ref().unwrap().bdm.clone());
        let mut w = duel(60.0, [set, demo_bac_set()]);
        act(&mut w, 0, BALL);
        until(&mut w, |w| !w.shots.is_empty());
        assert_eq!(w.fighters[0].skill_levels.of(&skill), 2);
        ticks(&mut w, 8);
        assert_eq!(w.fighters[0].skill_levels.of(&skill), 3);
        act(&mut w, 0, PLAIN);
        ticks(&mut w, 5);
        assert_eq!(w.fighters[0].skill_levels.of(&skill), 0);
    }

    #[test]
    fn a_shot_ends_at_the_ground() {
        let mut w = duel(30.0, [demo_bac_set(), demo_bac_set()]);
        act(&mut w, 0, BALL);
        until(&mut w, |w| !w.shots.is_empty());
        w.shots[0].flags &= !run::HOMING;
        w.shots[0].velocity = Vec3::new(0.0, -20.0, -5.0);
        until(&mut w, |w| w.shots[0].entry == demo_shot::BLAST);
        assert!(w.shots[0].position.y.abs() < 1.0);
        // Its fighter knows until the next action, the other one does not.
        assert!(w.fighters[0].shooting.met_ground);
        assert!(!w.fighters[1].shooting.met_ground);
        w.fighters[0].start_action(BALL as i32);
        assert!(!w.fighters[0].shooting.met_ground);
    }

    #[test]
    fn an_invisible_floor_is_no_ground_for_shots() {
        let floor = |layer| {
            let [a, b, c, d] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .map(|(x, z)| Vec3::new(x, 0.0, z) * 100.0);
            StageMesh::new_with_layers([([a, c, b], layer), ([a, d, c], layer)]).unwrap()
        };
        for (layer, meets) in [
            (stage_layer::GROUND, true),
            (stage_layer::INVISIBLE_WALL, false),
            (stage_layer::INVISIBLE_WALL_CAMERA, false),
        ] {
            let mut w = duel(30.0, [demo_bac_set(), demo_bac_set()]);
            w.terrain = Arc::new(Terrain::Mesh(floor(layer)));
            act(&mut w, 0, BALL);
            until(&mut w, |w| !w.shots.is_empty());
            w.shots[0].flags &= !run::HOMING;
            w.shots[0].velocity = Vec3::new(0.0, -20.0, -5.0);
            ticks(&mut w, 20);
            assert_eq!(w.fighters[0].shooting.met_ground, meets, "{layer}");
        }
    }

    #[test]
    fn the_stronger_of_two_shots_goes_on() {
        let strong = || {
            let mut set = demo_bac_set();
            let mut bsa = demo_bsa();
            edit_ball(&mut bsa, |hit| hit.power = 60);
            set.set_common_shots(bsa, set.common_shots.as_ref().unwrap().bdm.clone());
            set
        };
        for (sets, left) in [
            ([demo_bac_set(), demo_bac_set()], vec![]),
            ([strong(), demo_bac_set()], vec![0]),
            ([demo_bac_set(), strong()], vec![1]),
        ] {
            let mut w = duel(12.0, sets);
            act(&mut w, 0, BALL);
            act(&mut w, 1, BALL);
            until(&mut w, |w| w.shots.len() == 2);
            until(&mut w, |w| {
                w.shots.iter().any(|s| s.entry == demo_shot::BLAST)
            });
            let balls: Vec<_> = w
                .shots
                .iter()
                .filter(|s| s.entry == demo_shot::BALL)
                .map(|s| s.owner)
                .collect();
            assert_eq!(balls, left);
        }
    }

    /// Balls of this strength shot at each other, up to where they meet.
    fn balls_meet(gap: f32, power: i16) -> BattleWorld {
        let set = || {
            let mut set = demo_bac_set();
            let mut bsa = demo_bsa();
            edit_ball(&mut bsa, |hit| hit.power = power);
            set.set_common_shots(bsa, set.common_shots.as_ref().unwrap().bdm.clone());
            set
        };
        let mut w = duel(gap, [set(), set()]);
        act(&mut w, 0, BALL);
        act(&mut w, 1, BALL);
        until(&mut w, |w| w.shots.len() == 2);
        until(&mut w, |w| {
            w.shots.iter().any(|s| s.entry == demo_shot::BLAST)
        });
        w
    }

    fn clash_effects(w: &BattleWorld) -> usize {
        w.shot_events
            .iter()
            .filter(|e| matches!(e, ShotEvent::Contact { effect, .. } if effect.effect_id == 98))
            .count()
    }

    #[test]
    fn strong_shots_that_end_each_other_throw_back_who_is_near() {
        let w = balls_meet(12.4, 100);
        assert_eq!(clash_effects(&w), 1);
        for (f, away) in w.fighters.iter().zip([1.0, -1.0]) {
            assert_eq!(f.health, f.max_health - 50.0);
            assert_eq!(f.stats.recoverable_hp, 50.0);
            assert_eq!(f.state.id, MobStateId::BlowDown);
            assert!(f.move_velocity.z * away > 0.1, "{}", f.move_velocity);
        }
        // Out of reach there is only the effect.
        let w = balls_meet(20.0, 100);
        assert_eq!(clash_effects(&w), 1);
        assert!(w.fighters.iter().all(|f| f.health == f.max_health));
        // Weak ones just end.
        let w = balls_meet(12.4, 99);
        assert_eq!(clash_effects(&w), 0);
        assert!(w.fighters.iter().all(|f| f.health == f.max_health));
    }

    #[test]
    fn the_blast_of_a_clash_finishes_nobody_and_minds_armour() {
        let lost = [0, 1].map(|owner| LostShot {
            shot: owner as u32,
            owner,
            power: 100,
            point: Vec3::new(3.0, FIGHTER_HALF_HEIGHT, -7.0),
        });
        let mut w = duel(6.0, [demo_bac_set(), demo_bac_set()]);
        w.fighters[0].health = 20.0;
        w.fighters[1].damage.invincible_frames = 10.0;
        w.update_clashes(&lost);
        assert!(w.fighters[0].health > 0.0 && w.fighters[0].health < 1.0);
        assert!(!w.fighters[0].stats.ko);
        assert_eq!(w.fighters[1].health, w.fighters[1].max_health);
        assert_ne!(w.fighters[1].state.id, MobStateId::BlowDown);
        // The effect waits, the blast does not.
        w.fighters[1].damage.invincible_frames = 0.0;
        w.update_clashes(&lost);
        assert_eq!(clash_effects(&w), 1);
        assert_eq!(w.fighters[1].health, w.fighters[1].max_health - 50.0);
        // Not near each other, or not equally strong.
        for (apart, power) in [(1.0, 100), (0.0, 150)] {
            let mut w = duel(6.0, [demo_bac_set(), demo_bac_set()]);
            let mut lost = lost;
            lost[1].point.x += apart;
            lost[1].power = power;
            w.update_clashes(&lost);
            assert_eq!(clash_effects(&w), 0);
        }
    }

    /// The rival's action [`PLAIN`] with a volume of this kind around it.
    fn guards_with(flag: u16, power: u16) -> BacSet {
        let mut set = demo_bac_set();
        let mut bac = demo_bac();
        let item = first_hitbox(&mut bac, PLAIN);
        item.hdr.start_time = 0;
        item.hdr.duration = 40;
        item.hitbox_flags = flag;
        item.unk14 = power;
        item.shape_flags = 0;
        item.bone_index = 0;
        item.params = [0.0, 1.0, 0.0, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        set.slots[slot::CHARA] = Some(bac);
        set
    }

    fn shoot_at_guard(flag: u16, power: u16) -> BattleWorld {
        let mut w = duel(8.0, [demo_bac_set(), guards_with(flag, power)]);
        act(&mut w, 0, BALL);
        until(&mut w, |w| !w.shots.is_empty());
        act(&mut w, 1, PLAIN);
        w
    }

    #[test]
    fn a_bounced_shot_goes_back_to_its_sender() {
        let mut w = shoot_at_guard(item_flags::BOUNCE_SHOT, 0);
        until(&mut w, |w| w.shots.iter().any(|s| s.owner == 1));
        let back = w.shots.last().unwrap();
        assert!(back.direction.z > 0.9 && back.is_deflected());
        let health = w.fighters[0].health;
        until(&mut w, |w| w.fighters[0].health < health);
        assert_eq!(w.fighters[1].health, w.fighters[1].max_health);
    }

    #[test]
    fn a_reflected_shot_hits_nobody_anymore() {
        let mut w = shoot_at_guard(item_flags::REFLECT_SHOT, 0);
        until(&mut w, |w| w.shots[0].flags & run::THROWN_OFF != 0);
        until(&mut w, |w| w.shots.is_empty());
        for f in &w.fighters {
            assert_eq!(f.health, f.max_health);
        }
    }

    /// Fighter 1 behind a barrier, which its own shot 50 puts up, and fighter 0
    /// with a ball of strength 50 from the skill in `slot`.
    fn shoot_at_barrier(slot: i32, barrier: BsaReflect) -> BattleWorld {
        let mut set = demo_bac_set();
        let mut bsa = demo_bsa();
        let entry = bsa.entries[demo_shot::BALL].as_mut().unwrap();
        (entry.flags, entry.end, entry.next) = (entry_flags::LOOP, 900, -1);
        let frames = BsaFrames { first: 0, last: 0 };
        let falls = BsaCondition {
            kind: 5,
            flags: condition_flags::KEEP_FRAME,
            next: demo_shot::BLAST as i16,
            frame: 0,
            value: 0.0,
            metric: 0.0,
        };
        entry.sections = vec![
            BsaItems::Condition(vec![Timed {
                frames: BsaFrames {
                    first: 0,
                    last: 900,
                },
                item: falls,
            }]),
            BsaItems::Reflect(vec![Timed {
                frames,
                item: barrier,
            }]),
        ];
        // What is left of the barrier hits nobody.
        bsa.entries[demo_shot::BLAST].as_mut().unwrap().sections = Vec::new();
        set.set_common_shots(bsa, set.common_shots.as_ref().unwrap().bdm.clone());
        // Its hits freeze, poison and make invincible.
        let mut shooter = demo_bac_set();
        let mut bdm = shooter.common_shots.as_ref().unwrap().bdm.clone();
        for sub in (bdm.iter_mut())
            .flat_map(|b| &mut b.entries)
            .flat_map(|e| &mut e.sub_entries)
        {
            (sub.damage_type, sub.hit_stop, sub.remote_time) = (3, 8, 8);
            (sub.invincible_time, sub.status) = (-1, crate::status::status_flags::POISON);
        }
        shooter.set_common_shots(demo_bsa(), bdm);
        let mut w = duel(8.0, [shooter, set]);
        act(&mut w, 1, BALL);
        until(&mut w, |w| w.fighters[1].statuses.barrier.is_some());
        act(&mut w, 0, BALL);
        until(&mut w, |w| w.shots.iter().any(|s| s.owner == 0));
        for shot in w.shots.iter_mut().filter(|s| s.owner == 0) {
            shot.skill_slot = slot;
        }
        w
    }

    const BARRIER: BsaReflect = BsaReflect {
        mode: 0,
        unk02: 0,
        level: 50.0,
        supers: 1.0,
        kind: 0.0,
        scale: 1.0,
        value14: 1.0,
        unk18: [0.0; 2],
    };

    #[test]
    fn a_barrier_ends_the_shots_that_it_is_strong_enough_for() {
        let weak = BsaReflect {
            level: 49.0,
            ..BARRIER
        };
        let (supers, ultimates) = (0, 4);
        for (slot, barrier, holds) in [
            (-1, BARRIER, true),
            (7, BARRIER, true),
            (supers, BARRIER, true),
            (ultimates, BARRIER, false),
            (-1, weak, false),
        ] {
            let mut w = shoot_at_barrier(slot, barrier);
            let mut reflected = 0;
            for _ in 0..60 {
                ticks(&mut w, 1);
                let hits = w.resolved_hits.iter();
                reflected += hits.filter(|h| h.reflected).count();
            }
            let f = &w.fighters[1];
            let case = (slot, barrier.level);
            assert_eq!(f.health == f.max_health, holds, "{case:?}");
            assert_eq!(f.statuses.barrier.is_some(), holds, "{case:?}");
            assert_eq!(w.shots.iter().any(|s| s.owner == 1), holds, "{case:?}");
            assert_eq!(reflected, usize::from(holds), "{case:?}");
            assert!(w.shots.iter().all(|s| s.owner == 1), "{case:?}");
            assert_eq!(w.fighters[0].health, w.fighters[0].max_health);
        }
    }

    #[test]
    fn a_barrier_freezes_and_shields_only_if_its_file_says_so() {
        for (value14, stops) in [(1.0, false), (0.0, true)] {
            let mut w = shoot_at_barrier(-1, BsaReflect { value14, ..BARRIER });
            until(&mut w, |w| w.resolved_hits.iter().any(|h| h.reflected));
            let f = &w.fighters[1].damage;
            assert_eq!(f.invincible_frames > 0.0, stops);
            assert_eq!(f.hitstop_frames > 0.0, stops);
            assert!(!w.fighters[1].statuses.is_poisoned());
            assert_ne!(w.fighters[1].state.id, MobStateId::Damage);
        }
    }

    #[test]
    fn a_barrier_does_nothing_against_blows() {
        let mut w = shoot_at_barrier(-1, BARRIER);
        w.shots.retain(|s| s.owner == 1);
        w.fighters[1].position = w.fighters[0].position + Vec3::NEG_Z;
        act(&mut w, 0, PLAIN);
        until(&mut w, |w| w.fighters[1].health < w.fighters[1].max_health);
        assert!(w.fighters[1].statuses.barrier.is_some());
    }

    #[test]
    fn an_absorbed_shot_gives_ki() {
        let mut w = shoot_at_guard(item_flags::ABSORB_SHOT, 50);
        w.fighters[1].ki = 0.0;
        w.fighters[1].max_ki = 1000.0;
        until(&mut w, |w| w.fighters[1].ki > 0.0);
        // Version 1 of the damage of the last hit.
        assert_eq!(w.fighters[1].ki, 521.0);
        until(&mut w, |w| w.shots.is_empty());
        assert_eq!(w.fighters[1].health, w.fighters[1].max_health);
    }

    #[test]
    fn an_eraser_has_to_be_as_strong_as_the_shot() {
        for (power, blocked) in [(50, true), (49, false)] {
            let mut w = shoot_at_guard(item_flags::ERASE_SHOT, power);
            until(&mut w, |w| w.shots.is_empty());
            let f = &w.fighters[1];
            assert_eq!(f.health == f.max_health, blocked);
        }
    }

    #[test]
    fn items_find_their_file_by_kind_and_number() {
        let bank = |category, number, skill_id| ShotBank {
            category,
            number,
            skill_id,
            bsa: demo_bsa(),
            bdm: None,
        };
        let item = |category, skill_id| BacProjectile {
            category,
            skill_id,
            ..Default::default()
        };
        // Ultimate number 0 is not super number 0, nor skill id 0.
        let ultimate = bank(BacProjectile::category_of(1), 0, 5000);
        assert!(ultimate.has(&item(6, 0)));
        assert!(ultimate.has(&item(BacProjectile::SKILL, 5000)));
        assert!(!ultimate.has(&item(5, 0)));
        assert!(!ultimate.has(&item(BacProjectile::SKILL, 0)));
        let common = bank(BacProjectile::COMMON, 0, -1);
        assert!(common.has(&item(BacProjectile::COMMON, -1)));
        assert!(!common.has(&item(BacProjectile::SKILL, -1)));
        assert_eq!(BacProjectile::category_of(5), 12);
    }

    #[test]
    fn ki_blasts_wait_five_frames_for_the_first_target() {
        let mut s = Shooting::default();
        (0..4).for_each(|_| s.count_ready(true));
        assert!(!s.ready);
        s.count_ready(true);
        assert!(s.ready);
        (0..60).for_each(|_| s.count_ready(true));
        assert!(s.ready);
        s.count_ready(false);
        assert!(!s.ready);
    }
}
