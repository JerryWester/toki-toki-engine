//! DUAL ultimates: attacks of two fighters on one.
//!
//! The first blow (action 475 of the character) throws its target away. While
//! that flies, the one who struck stands and charges, and allies can join with
//! Guard + Heavy: they vanish, come out next to the target and strike it as
//! well (476). Then the target flies to a place that the stage has for this,
//! and the three play the actions of the skill, which nobody can leave.
//!
//! Ported from `dbxv2_slop_decomp`: `CombinationManager.cpp` (who can join, the
//! damage, the place), `HitCheck.cpp` (the two blows), the states in
//! `MobShareStateCombiStarter.cpp` and `MobShareStateCombiActivation.cpp`, and
//! `MobAction::vf34` with BAC type 0x18.
//!
//! What a fighter does by itself is in the states of `mob_state.rs`, which read
//! and write its [`DualPart`]. What takes more than one is in
//! [`BattleWorld::update_duals`].

use std::sync::Arc;

use glam::Vec3;
use toki_formats::bac::{BacDualSide, BacDualSkill};
use toki_formats::bcm::{BcmEntry, BcmFile};
use toki_formats::bdm::{BdmSubEntry, damage_type, state_index};
use toki_formats::combination::{DualSkill, Price};

use crate::checksum::{Checksum, StateHasher};
use crate::damage::{ResolvedHit, TakenHit, damage_type_to_state, takes_stamina};
use crate::forms::kind;
use crate::grab::PendingGrabDamage;
use crate::hit::HitResult;
use crate::mob_action::{SLOT_BASE_IDS, Trigger, slot};
use crate::mob_state::MobStateId;
use crate::mob_stats::calc_damage;
use crate::status::free;
use crate::terrain::Terrain;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, FIXED_DT, Fighter, SpawnTransform, buttons};

/// `receiver_type` of the commands for the first blow and for joining.
pub const RECEIVER_START: i32 = 11;
pub const RECEIVER_JOIN: i32 = 12;
/// The actions of the two blows, in the character's file.
const START_ACTION: i32 = 0x1db;
const JOIN_ACTION: i32 = 0x1dc;
/// Charging while the others get ready.
pub(crate) const WAIT_ACTION: i32 = 0x1c5;

/// Ticks of an offer before anybody can take it.
const JOIN_FROM: f32 = 55.0;
/// How long the target cannot recover if its actions don't say.
pub(crate) const TARGET_WAIT: f32 = 30.0;
/// The place is reached within this, or within one tick's way.
const ARRIVAL: f32 = 1.0;
/// Ticks beyond the way's own after which a target that is stuck counts as
/// there. The game has no such limit.
const FLIGHT_SLACK: f32 = 60.0;
/// The damage bonus of full mastery (`CreateOffer`), which goes with the
/// highest level that everyone has. The engine keeps no mastery.
const MASTERY_RATE: f32 = 1.5;
/// The ring of the banner runs out this long before the offer (0x1401c9950).
const BANNER_LEAD: f32 = 50.0;

/// [`BacDualSkill::flags`].
pub mod item_flags {
    /// The two sides move someone.
    pub const SIDE_A: u32 = 0x1;
    pub const SIDE_B: u32 = 0x2;
    /// They keep their height.
    pub const KEEP_HEIGHT: u32 = 0x4;
    /// The offset goes by the way the body points, not by the bone.
    pub const BY_BODY: u32 = 0x8;
    /// They are there at once.
    pub const NO_BLEND: u32 = 0x10;
    pub const KEEP_PITCH: u32 = 0x20;
    /// The fighter turns to the target, or also looks up and down.
    pub const FACE: u32 = 0x200;
    pub const FACE_AND_PITCH: u32 = 0x400;
    /// What happens when the action goes on.
    pub const TURN_AROUND: u32 = 0x800;
    pub const POSTURE_1: u32 = 0x1000;
    pub const POSTURE_2: u32 = 0x2000;
    /// When it goes on: on the ground, or at its end.
    pub const ON_GROUND: u32 = 0x1_0000;
    pub const AT_END: u32 = 0x2_0000;
}

/// A DUAL ultimate in a skill slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DualMove {
    pub skill: DualSkill,
    /// The commands without a button in the skill's BCM, each of which follows
    /// another one once a cancel window opens.
    pub follows: Vec<Follow>,
}

/// A command of a skill after another one. The same action can come several
/// times in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Follow {
    /// The place in the file of the one before, and its action.
    from: u16,
    action: i16,
    /// The same for this one.
    to: u16,
    next: i16,
}

impl DualMove {
    pub fn new(skill: &DualSkill, bcm: Option<&BcmFile>) -> Self {
        let mut follows = Vec::new();
        let entries = bcm.map_or(&[][..], |b| &b.entries[..]);
        // The first one is no command, but holds the others.
        for (from, entry) in entries.iter().enumerate().skip(1) {
            let sibling = |&i: &usize| entries.get(i)?.sibling;
            let children = std::iter::successors(entry.child, sibling).take(entries.len());
            let mut children = children.filter_map(|i| Some((i, entries.get(i)?)));
            let next = children.find(|(_, e)| e.button_mask == 0 && e.bac_id >= 0);
            if entry.bac_id >= 0
                && let Some((to, next)) = next
            {
                follows.push(Follow {
                    from: from as u16,
                    action: entry.bac_id,
                    to: to as u16,
                    next: next.bac_id,
                });
            }
        }
        Self {
            skill: skill.clone(),
            follows,
        }
    }

    /// What follows the action of this command. 0 is the first with the action.
    fn after(&self, command: u16, action: i32) -> Option<Follow> {
        let plays = |f: &&Follow| i32::from(f.action) == action;
        let mut follows = self.follows.iter().filter(plays);
        follows.find(|f| command == 0 || f.from == command).copied()
    }
}

/// Which of the two blows a fighter is striking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualBlow {
    /// For the ultimate in this skill slot.
    Start(u8),
    Join,
}

/// How the current action goes on ([`BacDualSkill::next`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DualStep {
    pub flags: u32,
    pub next: i16,
    pub end: i16,
}

/// Someone that the fighter's action moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hold {
    side: BacDualSide,
    flags: u32,
    from: Vec3,
    blend: f32,
}

/// Where the target flies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Flight {
    pub to: SpawnTransform,
    pub speed: f32,
    pub ticks_left: f32,
}

/// A fighter's part in such an attack (`Mob +0xb10`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DualPart {
    /// The blow that it is striking.
    pub blow: Option<DualBlow>,
    /// It may strike the second one now.
    pub can_join: bool,
    /// Whose skill is played, and the slot it is in there.
    pub(crate) owner_id: Option<u32>,
    pub(crate) slot: u8,
    /// Its first action, an entry of the skill's file.
    pub(crate) action: i16,
    /// The attack is over, or never came to be.
    pub(crate) is_over: bool,
    /// The target's action calls for the fighter's own, which then runs.
    pub(crate) called: bool,
    pub(crate) started: bool,
    /// What the target's action called for in this tick: the owner, the
    /// partner.
    pub(crate) calls: [bool; 2],
    pub(crate) step: Option<DualStep>,
    /// The command of the skill that its action is from, 0 for the first.
    command: u16,
    pub(crate) holds: [Option<Hold>; 2],
    /// [`item_flags::FACE`] and [`item_flags::FACE_AND_PITCH`] in this tick.
    pub(crate) faces: u32,
    pub(crate) flight: Option<Flight>,
    pub(crate) arrived: bool,
    /// How long the target cannot recover, from its action.
    pub(crate) wait: Option<f32>,
    pub(crate) has_waited: bool,
    /// The target can be hit again.
    pub(crate) is_open: bool,
    /// What the target takes, after `damage_rate`.
    pub(crate) pending_damage: Option<PendingGrabDamage>,
    /// The computer: how many times it has thought about joining, and when it
    /// will press.
    thoughts: u8,
    answer: Option<f32>,
}

impl DualPart {
    /// Where the one who began it has the skill.
    pub fn skill_slot(&self) -> u8 {
        self.slot
    }

    /// What is left of it in any other state.
    pub(crate) fn without_state(&self) -> Self {
        Self {
            can_join: self.can_join,
            thoughts: self.thoughts,
            answer: self.answer,
            ..Self::default()
        }
    }
}

impl Checksum for DualPart {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            blow,
            can_join,
            owner_id,
            slot,
            action,
            is_over,
            called,
            started,
            calls,
            step,
            command,
            holds,
            faces,
            flight,
            arrived,
            wait,
            has_waited,
            is_open,
            pending_damage,
            thoughts,
            answer,
        } = self;
        let blow = blow.map_or(0, |b| match b {
            DualBlow::Join => 1,
            DualBlow::Start(slot) => 2 + u32::from(slot),
        });
        blow.checksum(h);
        can_join.checksum(h);
        owner_id.checksum(h);
        u32::from(*slot).checksum(h);
        i32::from(*action).checksum(h);
        u32::from(*command).checksum(h);
        for flag in [is_over, called, started, arrived, has_waited, is_open] {
            flag.checksum(h);
        }
        calls[..].checksum(h);
        if let Some(DualStep { flags, next, end }) = step {
            flags.checksum(h);
            i32::from(*next).checksum(h);
            i32::from(*end).checksum(h);
        }
        for hold in holds {
            hold.is_some().checksum(h);
            let Some(Hold {
                side,
                flags,
                from,
                blend,
            }) = hold
            else {
                continue;
            };
            i32::from(side.who).checksum(h);
            (u32::from(side.bone) << 16 | u32::from(side.moved_bone)).checksum(h);
            Vec3::from(side.offset).checksum(h);
            flags.checksum(h);
            from.checksum(h);
            blend.checksum(h);
        }
        faces.checksum(h);
        if let Some(Flight {
            to,
            speed,
            ticks_left,
        }) = flight
        {
            to.position.checksum(h);
            to.forward.checksum(h);
            speed.checksum(h);
            ticks_left.checksum(h);
        }
        wait.checksum(h);
        pending_damage.checksum(h);
        u32::from(*thoughts).checksum(h);
        answer.checksum(h);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The target flies, and allies can join.
    Offer,
    /// One has, and the target flies to the place.
    Flight,
    /// The skill's own actions play.
    Attack,
}

/// A DUAL ultimate from its first blow on.
#[derive(Debug, Clone, PartialEq)]
pub struct Dual {
    pub stage: Stage,
    pub owner: usize,
    pub target: usize,
    pub partner: Option<usize>,
    /// The owner's skill slot.
    pub slot: u8,
    /// The allies who can join.
    pub can_join: Vec<usize>,
    /// Ticks since the offer, or since someone joined, and how many the offer
    /// lasts.
    pub elapsed: f32,
    pub frames: f32,
    /// How fast the target flies.
    speed: f32,
    damage: f32,
}

impl Checksum for Dual {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            stage,
            owner,
            target,
            partner,
            slot,
            can_join,
            elapsed,
            frames,
            speed,
            damage,
        } = self;
        (*stage as u32).checksum(h);
        owner.checksum(h);
        target.checksum(h);
        partner.checksum(h);
        u32::from(*slot).checksum(h);
        can_join.checksum(h);
        elapsed.checksum(h);
        frames.checksum(h);
        speed.checksum(h);
        damage.checksum(h);
    }
}

/// What the HUD tells a player about an offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    /// The one who struck first, and waits.
    Waiting,
    /// An ally who can join.
    CanJoin,
    /// The other side.
    Opponent,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Banner {
    pub kind: BannerKind,
    /// Which attack it is about, to notice a new one.
    pub owner: usize,
    /// How much of the time to join is over, up to 1.
    pub progress: f32,
    /// Ticks since it came up.
    pub elapsed: f32,
}

/// The command without what it costs: these two have prices of their own.
pub(crate) fn without_costs(entry: &BcmEntry) -> BcmEntry {
    let mut free = *entry;
    free.aux_3c[1] = 0;
    free.aux_3c[2] = 0;
    free.stamina_cost = 0;
    free.ki_limit = 0;
    free
}

/// What the blow of this command costs (`.cns`).
pub(crate) fn price(entry: &BcmEntry, bac: &crate::BacSet) -> Option<Price> {
    let duals = bac.duals.as_ref()?;
    match entry.receiver_type {
        RECEIVER_START => Some(duals.start_price),
        RECEIVER_JOIN => Some(duals.join_price),
        _ => None,
    }
}

/// Which blow a command stands for, and its action.
pub(crate) fn blow_of(entry: &BcmEntry, slot: Option<u8>) -> Option<(DualBlow, i32)> {
    let base = SLOT_BASE_IDS[slot::CHARA];
    match entry.receiver_type {
        RECEIVER_START => Some((DualBlow::Start(slot?), START_ACTION + base)),
        RECEIVER_JOIN => Some((DualBlow::Join, JOIN_ACTION + base)),
        _ => None,
    }
}

impl MobStateId {
    /// `MobStateUtil::IsInCombi`.
    pub fn is_dual(self) -> bool {
        (Self::DualStarterWait as i32..=Self::DualTarget as i32).contains(&(self as i32))
    }

    /// Nothing else reaches a fighter in these.
    pub(crate) fn is_dual_attack(self) -> bool {
        self.is_dual() && !matches!(self, Self::DualStarterWait | Self::DualStarterDamage)
    }
}

impl Fighter {
    /// The DUAL ultimate in a skill slot.
    pub fn dual_move(&self, slot: u8) -> Option<&DualMove> {
        let info = self.mob_action.bac().skill_info.get(usize::from(slot))?;
        info.as_ref()?.dual.as_ref()
    }

    /// Whether its buttons start anything while it takes part in one.
    pub(crate) fn is_bound_by_dual(&self) -> bool {
        match self.state.id {
            MobStateId::DualStarterDamage => !self.dual.is_over,
            MobStateId::DualTarget => !self.dual.is_open,
            state => state.is_dual(),
        }
    }

    pub(crate) fn pay(&mut self, price: Price) {
        match price {
            Price::Ki(ki) => {
                if !self.keeps_ki() {
                    self.use_ki(f32::from(ki));
                }
            }
            Price::Health(health) => {
                if !self.is_free(free::HEALTH) {
                    self.health = (self.health - f32::from(health)).max(1.0);
                }
            }
            Price::Stamina(stamina) => {
                if !self.is_free(free::STAMINA) {
                    let cost = f32::from(stamina) * self.stamina_cost_rate();
                    self.stamina = (self.stamina - cost).max(0.0);
                }
            }
        }
    }

    /// BAC type 0x18 (`MobAction::vf34`).
    pub(crate) fn run_dual_item(&mut self, item: &BacDualSkill, trigger: Trigger) {
        if !self.state.id.is_dual_attack() {
            return;
        }
        if item.flags & (item_flags::ON_GROUND | item_flags::AT_END) != 0 {
            self.dual.step = Some(DualStep {
                flags: item.flags,
                next: item.next,
                end: item.end,
            });
        }
        if matches!(trigger, Trigger::Exit | Trigger::EnterAndExit) {
            self.dual.holds = [None; 2];
            return;
        }
        for (i, flag) in [item_flags::SIDE_A, item_flags::SIDE_B]
            .into_iter()
            .enumerate()
        {
            let (side, flags) = (item.sides[i], item.flags);
            let hold = &mut self.dual.holds[i];
            if flags & flag == 0 {
                *hold = None;
            } else if hold.is_none_or(|h| h.side != side || h.flags != flags) {
                *hold = Some(Hold {
                    side,
                    flags,
                    from: Vec3::ZERO,
                    blend: 0.0,
                });
            }
        }
        self.dual.faces = item.flags & (item_flags::FACE | item_flags::FACE_AND_PITCH);
    }

    /// Plays an entry of the owner's skill.
    pub(crate) fn start_dual_action(&mut self, entry: i32) {
        self.dual.step = None;
        self.dual.command = 0;
        self.dual.holds = [None; 2];
        let base = self.mob_action.bac().base_ids[slot::SKILL0 + usize::from(self.dual.slot)];
        self.start_action(base + entry);
    }

    /// `UpdateRequests`: goes on with the next action once this one is done.
    /// Returns the state that the last one leads to.
    pub(crate) fn update_dual_steps(&mut self) -> Option<MobStateId> {
        let base = self.mob_action.current_bac_base_id();
        let action = self.mob_action.action_id() - base;
        let skill = self.mob_action.active_bac().skill_info[usize::from(self.dual.slot)].as_ref();
        let follow = skill.and_then(|s| s.dual.as_ref()?.after(self.dual.command, action));
        let frame = self.mob_action.command_frame() >> 16;
        if let Some(next) = follow
            && self.mob_action.is_in_cancel_window(0x4, frame)
        {
            self.start_dual_action(i32::from(next.next));
            self.dual.command = next.to;
            return None;
        }
        let step = self.dual.step.unwrap_or(DualStep {
            flags: item_flags::AT_END,
            next: -1,
            end: 0,
        });
        let has = |flag| step.flags & flag != 0;
        let landed =
            has(item_flags::ON_GROUND) && self.on_ground() && self.damage.ground_bounce_lock <= 0.0;
        let ended = has(item_flags::AT_END) && self.mob_action.is_current_anim_finished();
        // Without its animation the action would never end.
        if !landed && !ended && self.mob_action.is_active() {
            return None;
        }
        if landed {
            self.set_grounded();
        }
        if has(item_flags::TURN_AROUND) {
            self.face_dir(-self.facing, false);
        }
        if has(item_flags::POSTURE_1) {
            self.damage.posture = 1;
        } else if has(item_flags::POSTURE_2) {
            self.damage.posture = 2;
        }
        if step.next >= 0 && self.mob_action.is_active() {
            self.start_dual_action(step.next.into());
            return None;
        }
        Some(match step.end {
            1 => MobStateId::Bound,
            2 => MobStateId::Down,
            _ => MobStateId::Fw,
        })
    }

    /// One tick of the target's way to the place (`TargetMoveTo`).
    pub(crate) fn fly_to_place(&mut self) {
        self.move_velocity = Vec3::ZERO;
        let Some(flight) = &mut self.dual.flight else {
            self.dual.arrived = true;
            return;
        };
        let goal = flight.to.position + Vec3::Y * FIGHTER_HALF_HEIGHT;
        let way = goal - self.position;
        let speed = flight.speed * self.damage.speed();
        flight.ticks_left -= 1.0;
        if way.length() < speed.max(ARRIVAL) || flight.ticks_left <= 0.0 {
            let forward = flight.to.forward;
            self.move_velocity = way;
            self.face_dir(forward, true);
            self.dual.arrived = true;
        } else {
            let dir = way.normalize();
            self.move_velocity = dir * speed;
            self.face_dir(-dir, false);
        }
    }
}

impl BattleWorld {
    /// The attack that a fighter takes part in, or has an offer for.
    fn dual_of(&self, fighter: usize) -> Option<&Dual> {
        self.duals
            .iter()
            .find(|d| d.owner == fighter || d.target == fighter || d.partner == Some(fighter))
    }

    /// The offer on the screen of the one that the camera follows.
    pub fn dual_banner(&self, viewer: usize) -> Option<Banner> {
        self.duals.iter().find_map(|d| {
            if d.stage != Stage::Offer || d.target == viewer {
                return None;
            }
            let kind = if d.owner == viewer {
                BannerKind::Waiting
            } else if d.can_join.contains(&viewer) {
                BannerKind::CanJoin
            } else if self.is_ally(d.owner, viewer) {
                return None;
            } else {
                BannerKind::Opponent
            };
            Some(Banner {
                kind,
                owner: d.owner,
                progress: d.progress(),
                elapsed: d.elapsed,
            })
        })
    }

    /// Whether the attack is on that the fighters' own views follow.
    pub fn dual_attack_of(&self, fighter: usize) -> Option<&Dual> {
        self.dual_of(fighter).filter(|d| d.stage != Stage::Offer)
    }

    /// `CanBePartner`, with what `CreateOffer` asks of allies.
    fn can_join_dual(&self, owner: usize, target: usize, slot: u8, ally: usize) -> bool {
        let f = &self.fighters[ally];
        if ally == owner || ally == target || !self.is_ally(owner, ally) {
            return false;
        }
        let is_out = f.is_away() || f.stats.ko || f.is_down() || f.state.id.is_dual();
        if is_out || !may_take_part(f) {
            return false;
        }
        let Some(dual) = self.fighters[owner].dual_move(slot) else {
            return false;
        };
        let bac = f.mob_action.bac();
        let has_it = (bac.skill_info.iter().flatten())
            .filter_map(|s| s.dual.as_ref())
            .any(|own| own.skill.id == dual.skill.id);
        let is_named = bac.chara_id.is_some_and(|id| {
            let mut partners = dual.skill.partners.iter();
            partners.any(|p| u32::try_from(*p) == Ok(id))
        });
        bac.created.is_some() || has_it || is_named && bac.known_duals.contains(&dual.skill.id)
    }

    /// Whether the hit begins a DUAL ultimate or is the one that joins
    /// (`HitCheck::Run`). Such a hit does nothing else.
    pub(crate) fn try_dual_blow(
        &mut self,
        hit: &HitResult,
        sub: &BdmSubEntry,
        taken: &TakenHit,
    ) -> bool {
        if hit.by_itself || hit.shot.is_some() || taken.armored || hit.skill_slot >= 0 {
            return false;
        }
        let (attacker, victim) = (hit.attacker, hit.victim);
        let v = &self.fighters[victim];
        if self.is_ally(attacker, victim) || v.state.id == MobStateId::Dokabaki {
            return false;
        }
        let Some(blow) = self.fighters[attacker].dual.blow else {
            return false;
        };
        let mut reaction = damage_type_to_state(taken.code, v);
        if takes_stamina(v, false, reaction) && !v.stats.is_stamina_broken() {
            let rate =
                self.fighters[attacker].stats.stamina_attack_scale * v.stats.stamina_defense_scale;
            let cost = (f32::from(sub.damage_special) + f32::from(hit.ki_bac)) * rate;
            if cost >= v.stamina {
                reaction = Some(MobStateId::GuardBreak);
            }
        }
        if matches!(reaction, None | Some(MobStateId::DamageGuard)) {
            return false;
        }
        match blow {
            DualBlow::Start(slot) => {
                let breaks = reaction == Some(MobStateId::GuardBreak);
                // Broken guards fly like any other target.
                let sub = if breaks {
                    let entry = self
                        .hit_bdm(hit)
                        .and_then(|b| b.find(hit.bdm_entry_id.into()));
                    let first = entry.and_then(|e| e.sub_entries.first().copied());
                    first.unwrap_or(*sub)
                } else {
                    *sub
                };
                self.offer_dual(hit, &sub, slot, breaks)
            }
            DualBlow::Join => self.join_dual(hit, sub),
        }
    }

    /// `CreateOffer`.
    fn offer_dual(&mut self, hit: &HitResult, sub: &BdmSubEntry, slot: u8, breaks: bool) -> bool {
        let (owner, target) = (hit.attacker, hit.victim);
        if self.duals.iter().any(|d| d.stage != Stage::Offer)
            || !may_take_part(&self.fighters[owner])
        {
            return false;
        }
        let can_join: Vec<usize> = (0..self.fighters.len())
            .filter(|&i| self.can_join_dual(owner, target, slot, i))
            .collect();
        if can_join.is_empty() {
            return false;
        }
        // The one that is flying already starts over.
        self.end_duals(|d| d.target == target || d.owner == owner || d.owner == target);

        let code = if breaks {
            damage_type::BLOW_B
        } else {
            sub.damage_type
        };
        let facing = self.fighters[owner].facing;
        let terrain = Arc::clone(&self.terrain);
        let v = &mut self.fighters[target];
        v.note_blow_of(hit, sub, code);
        v.be_invincible_after(sub);
        if breaks {
            let max = v.max_stamina;
            v.stats.start_stamina_break(-1.0, &mut v.stamina, max);
        }
        v.dual = DualPart::default();
        v.enter_damage_state(
            MobStateId::DualStarterDamage,
            sub,
            hit.origin,
            facing,
            None,
            &terrain,
        );
        let a = &mut self.fighters[owner];
        a.damage.hit_landed = true;
        a.dual = DualPart::default();
        a.change_state(MobStateId::DualStarterWait);
        self.stop_for_blow(hit, sub);
        let frames = f32::from(sub.knockback_delay());
        self.duals.push(Dual {
            speed: sub.launch[2],
            ..Dual::offer([owner, target], slot, can_join, frames)
        });
        self.note_dual_blow(hit, sub, MobStateId::DualStarterDamage, breaks);
        true
    }

    /// `CreateStart`.
    fn join_dual(&mut self, hit: &HitResult, sub: &BdmSubEntry) -> bool {
        let (partner, target) = (hit.attacker, hit.victim);
        let Some(index) = self.duals.iter().position(|d| {
            d.stage == Stage::Offer && d.target == target && d.can_join.contains(&partner)
        }) else {
            return false;
        };
        let owner = self.duals[index].owner;
        if self.fighters[target].state.id != MobStateId::DualStarterDamage
            || self.fighters[owner].state.id != MobStateId::DualStarterWait
        {
            return false;
        }
        let slot = self.duals[index].slot;
        let Some(skill) = self.fighters[owner]
            .dual_move(slot)
            .map(|d| d.skill.clone())
        else {
            return false;
        };
        let damage = self.dual_damage(owner, partner, slot);
        let part = DualPart {
            owner_id: Some(self.fighters[owner].id),
            slot,
            ..DualPart::default()
        };

        let v = &mut self.fighters[target];
        v.note_blow_of(hit, sub, sub.damage_type);
        v.stats.last_attacker = Some(partner);
        let to = self.place_for_dual(target);
        let speed = sub.launch[2].max(0.01);
        let v = &mut self.fighters[target];
        v.lose_throw();
        v.dual = DualPart {
            action: skill.flight_action,
            flight: to.map(|to| Flight {
                to,
                speed,
                ticks_left: to.position.distance(v.feet()) / speed * 1.5 + FLIGHT_SLACK,
            }),
            ..part.clone()
        };
        self.borrow_dual_skill(owner, target, slot);
        self.fighters[target].change_state(MobStateId::DualTargetFlight);

        let a = &mut self.fighters[owner];
        a.dual = DualPart {
            action: skill.owner_action,
            ..part.clone()
        };
        a.change_state(MobStateId::DualOwnerWait);
        let p = &mut self.fighters[partner];
        p.dual = DualPart {
            action: skill.partner_action,
            ..part
        };
        p.change_state(MobStateId::DualPartnerWait);
        self.stop_for_blow(hit, sub);

        let mut dual = self.duals.swap_remove(index);
        dual.stage = Stage::Flight;
        dual.partner = Some(partner);
        dual.elapsed = 0.0;
        dual.speed = speed;
        dual.damage = damage;
        // Only one goes on at a time.
        self.end_duals(|_| true);
        self.duals.push(dual);
        self.note_dual_blow(hit, sub, MobStateId::DualTargetFlight, false);
        true
    }

    fn borrow_dual_skill(&mut self, owner: usize, by: usize, slot: u8) {
        let theirs = self.fighters[owner].mob_action.bac();
        let own = self.fighters[by].mob_action.bac();
        let set = Arc::new(own.with_skill_of(theirs, usize::from(slot)));
        self.fighters[by].borrow_bac(Some(set));
    }

    /// The freeze and the slow motion of a blow.
    fn stop_for_blow(&mut self, hit: &HitResult, sub: &BdmSubEntry) {
        let a = &mut self.fighters[hit.attacker].damage;
        a.raise_hitstop(f32::from(sub.hit_stop));
        a.raise_slow(
            f32::from(sub.attacker_slow_frames()),
            sub.attacker_slow_rate(),
        );
        let v = &mut self.fighters[hit.victim].damage;
        v.raise_hitstop(f32::from(sub.remote_time));
        v.raise_slow(f32::from(sub.victim_slow_frames()), sub.victim_slow_rate());
    }

    /// Lets sounds, effects and the camera know of a blow without damage.
    fn note_dual_blow(
        &mut self,
        hit: &HitResult,
        sub: &BdmSubEntry,
        next: MobStateId,
        breaks: bool,
    ) {
        self.resolved_hits.push(ResolvedHit {
            attacker: hit.attacker,
            victim: hit.victim,
            hit_id: hit.hit_id,
            bdm_entry_id: hit.bdm_entry_id.into(),
            damage: 0.0,
            guarded: false,
            just_guarded: false,
            guard_broken: breaks && hit.bdm_state as usize == state_index::GUARD,
            super_armored: false,
            reflected: false,
            ko: false,
            next_state: Some(next),
            special: None,
            skill_slot: if sub.damage_type == damage_type::NONE {
                -1
            } else {
                hit.skill_slot
            },
            source: hit.into(),
        });
    }

    /// `m_damageRate88`: the attack value of the two together, which is higher
    /// the less health they have left. Each created character takes 5% off.
    fn dual_damage(&self, owner: usize, partner: usize, slot: u8) -> f32 {
        let pair = [owner, partner].map(|i| &self.fighters[i]);
        let is_ki = self.is_ki_dual(owner, slot);
        let attack = pair.map(|f| {
            let s = &f.stats;
            let value = if is_ki {
                s.attack_ki * s.attack_scale.ki_blast_super
            } else {
                s.attack_melee * s.attack_scale.strike_super
            };
            value * f.assisted.attack
        });
        let [health, max] = [
            pair.map(|f| f.health).iter().sum::<f32>(),
            pair.map(|f| f.max_health).iter().sum::<f32>(),
        ];
        let share = (health / max.max(1.0)).clamp(0.0, 1.0);
        let by_health = if share <= 0.5 {
            1.3 - 0.6 * share
        } else {
            1.4 - 0.8 * share
        };
        let created = pair
            .iter()
            .filter(|f| f.mob_action.bac().created.is_some())
            .count();
        let by_kind = 1.0 - 0.05 * created as f32;
        (attack[0] + attack[1]) * 0.5 * MASTERY_RATE * by_health * by_kind
    }

    fn is_ki_dual(&self, owner: usize, slot: u8) -> bool {
        let info = &self.fighters[owner].mob_action.bac().skill_info[usize::from(slot)];
        info.as_ref().is_some_and(|s| matches!(s.kind, 1 | 6))
    }

    /// `FindMarker`: where the attack takes place: one 20 to 40 m from the
    /// target if there is one in view, or else the farthest of the closer ones,
    /// or the nearest beyond. Without any in view it is the nearest of all.
    fn place_for_dual(&self, target: usize) -> Option<SpawnTransform> {
        const NEAR: f32 = 400.0;
        const FAR: f32 = 1600.0;
        let from = self.fighters[target].middle();
        let mut places: Vec<_> = self
            .dual_places
            .iter()
            .map(|p| (from.distance_squared(p.position), *p))
            .collect();
        places.sort_by(|a, b| a.0.total_cmp(&b.0));
        let in_view = |p: &&(f32, SpawnTransform)| {
            !(self.terrain).blocks_ray(from, p.1.position + Vec3::Y * 0.1)
        };
        let middle = |p: &&(f32, SpawnTransform)| p.0 > NEAR && p.0 <= FAR;
        let found = (places.iter().filter(middle).find(in_view))
            .or_else(|| places.iter().rev().filter(|p| p.0 <= NEAR).find(in_view))
            .or_else(|| places.iter().filter(|p| p.0 > FAR).find(in_view))
            .or(places.first());
        found.map(|p| p.1)
    }

    /// Ends these, and lets everyone in them go.
    fn end_duals(&mut self, which: impl Fn(&Dual) -> bool) {
        let (ended, rest) = std::mem::take(&mut self.duals)
            .into_iter()
            .partition(|d| which(d));
        self.duals = rest;
        let ended: Vec<Dual> = ended;
        for dual in ended {
            for i in [Some(dual.owner), Some(dual.target), dual.partner]
                .into_iter()
                .flatten()
            {
                let f = &mut self.fighters[i];
                if f.state.id.is_dual() {
                    f.dual.is_over = true;
                }
            }
        }
    }

    /// Runs what goes on between the fighters, after all have moved.
    pub(crate) fn update_duals(&mut self, terrain: &Terrain) {
        for f in &mut self.fighters {
            f.dual.can_join = false;
        }
        for index in 0..self.duals.len() {
            self.duals[index].elapsed += 1.0;
            match self.duals[index].stage {
                Stage::Offer => self.update_dual_offer(index),
                Stage::Flight => self.update_dual_flight(index, terrain),
                Stage::Attack => self.update_dual_attack(index, terrain),
            }
        }
        let over: Vec<Dual> = (self.duals.iter())
            .filter(|d| self.is_dual_over(d))
            .cloned()
            .collect();
        if !over.is_empty() {
            self.end_duals(|d| over.contains(d));
        }
    }

    /// `ShouldLeave`.
    fn is_dual_over(&self, d: &Dual) -> bool {
        let state = |i: usize| self.fighters[i].state.id;
        let is_out = |i: usize| self.fighters[i].stats.ko || self.fighters[i].is_away();
        let members = [Some(d.owner), Some(d.target), d.partner];
        if members.into_iter().flatten().any(is_out) || self.is_ally(d.owner, d.target) {
            return true;
        }
        match d.stage {
            Stage::Offer => {
                d.elapsed >= d.frames
                    || state(d.owner) != MobStateId::DualStarterWait
                    || state(d.target) != MobStateId::DualStarterDamage
            }
            Stage::Flight => members
                .into_iter()
                .flatten()
                .any(|i| !state(i).is_dual_attack()),
            // Each leaves when its own actions are over.
            Stage::Attack => !members
                .into_iter()
                .flatten()
                .any(|i| state(i).is_dual_attack()),
        }
    }

    fn update_dual_offer(&mut self, index: usize) {
        let d = self.duals[index].clone();
        // Who strikes the second blow aims at this target.
        for &ally in &d.can_join {
            let f = &mut self.fighters[ally];
            if f.dual.blow == Some(DualBlow::Join) && f.state.id == MobStateId::Skill {
                f.lock_on = Some(d.target);
            } else {
                f.dual.can_join = d.elapsed >= JOIN_FROM && !f.state.id.is_dual();
            }
        }
    }

    fn update_dual_flight(&mut self, index: usize, terrain: &Terrain) {
        let d = self.duals[index].clone();
        if !self.fighters[d.target].dual.arrived || self.is_dual_over(&d) {
            return;
        }
        let (Some(partner), Some(skill)) = (
            d.partner,
            self.fighters[d.owner]
                .dual_move(d.slot)
                .map(|m| m.skill.clone()),
        ) else {
            return;
        };
        self.duals[index].stage = Stage::Attack;
        self.duals[index].elapsed = 0.0;
        for (i, state, aim) in [
            (d.owner, MobStateId::DualOwner, d.target),
            (partner, MobStateId::DualPartner, d.target),
            (d.target, MobStateId::DualTarget, d.owner),
        ] {
            let f = &mut self.fighters[i];
            f.lock_on = Some(aim);
            f.move_velocity = Vec3::ZERO;
            if state == MobStateId::DualTarget {
                f.dual.action = skill.target_action;
            }
            f.change_state(state);
            // The first frame calls the one who begins.
            f.run_body_items(Some(terrain));
        }
    }

    fn update_dual_attack(&mut self, index: usize, terrain: &Terrain) {
        let d = self.duals[index].clone();
        let Some(partner) = d.partner else { return };
        let calls = std::mem::take(&mut self.fighters[d.target].dual.calls);
        for (i, called) in [d.owner, partner].into_iter().zip(calls) {
            self.fighters[i].dual.called |= called;
        }
        // Until here it charged in its own way.
        if calls[1] && !self.fighters[partner].mob_action.is_borrowing_bac() {
            self.borrow_dual_skill(d.owner, partner, d.slot);
        }

        if let Some(hit) = self.fighters[d.target].dual.pending_damage.take() {
            self.hurt_by_dual(&d, hit);
        }

        let all = [d.owner, d.target, partner];
        for anchor in all {
            if !self.fighters[anchor].state.id.is_dual_attack() {
                continue;
            }
            for side in 0..2 {
                let Some(mut hold) = self.fighters[anchor].dual.holds[side] else {
                    continue;
                };
                let who = usize::try_from(hold.side.who - 1).ok();
                let Some(&moved) = who.and_then(|w| all.get(w)) else {
                    continue;
                };
                if moved != anchor && self.fighters[moved].state.id.is_dual_attack() {
                    self.hold_in_place(anchor, moved, &mut hold, terrain);
                    self.fighters[anchor].dual.holds[side] = Some(hold);
                }
            }
        }

        // The two turn to the target where it is now.
        let goal = self.fighters[d.target].middle();
        for i in [d.owner, partner] {
            let f = &mut self.fighters[i];
            let faces = std::mem::take(&mut f.dual.faces);
            if faces == 0 || !f.state.id.is_dual_attack() {
                continue;
            }
            let way = goal - f.middle();
            f.face_dir(way, true);
            let pitch = faces & item_flags::FACE_AND_PITCH != 0;
            f.set_pitch(
                if pitch {
                    crate::mob_move::pitch_of(way)
                } else {
                    0.0
                },
                true,
            );
        }
        self.fighters[d.target].dual.faces = 0;
    }

    /// Puts `moved` where the action of `anchor` wants it.
    fn hold_in_place(&mut self, anchor: usize, moved: usize, hold: &mut Hold, terrain: &Terrain) {
        /// Shares of the way per tick.
        const BLEND: f32 = FIXED_DT * 8.0;
        let has = |flag| hold.flags & flag != 0;
        if !has(item_flags::KEEP_PITCH) {
            self.fighters[moved].set_pitch(0.0, true);
        }
        let a = &self.fighters[anchor];
        let (bone, axes) = a.slot_world(hold.side.bone);
        let axes = if has(item_flags::BY_BODY) {
            a.orientation()
        } else {
            axes
        };
        let m = &self.fighters[moved];
        let (moved_bone, _) = m.slot_world(hold.side.moved_bone);
        let mut to = bone + (m.position - moved_bone) + axes * Vec3::from(hold.side.offset);
        if has(item_flags::KEEP_HEIGHT) {
            to.y = m.position.y;
        }
        if hold.blend == 0.0 {
            hold.from = m.position;
        }
        if m.in_air() || has(item_flags::NO_BLEND) {
            hold.blend = 1.0;
        }
        let to = hold.from.lerp(to, hold.blend);
        hold.blend = (hold.blend + BLEND).min(1.0);

        // On the way out from the anchor, so that nobody ends up behind a wall.
        let up = Vec3::Y * FIGHTER_HALF_HEIGHT;
        let from = self.fighters[anchor].position;
        let (arena_radius, ceiling) = (self.arena_radius, self.ceiling);
        let m = &mut self.fighters[moved];
        let end = if hold.blend < 1.0 { m.position } else { from };
        let there = terrain.move_body(end - up, to - up, m.body, true);
        m.floor = there.floor;
        m.no_footing = there.no_footing;
        let mut position = there.feet + up;
        position.y = position.y.min(ceiling);
        let flat = position.with_y(0.0);
        if flat.length() > arena_radius {
            let pulled = flat.normalize() * arena_radius;
            position = pulled.with_y(position.y);
        }
        m.position = position;
        m.velocity = Vec3::ZERO;
    }

    /// Damage from BAC function 0x02 of the target's actions.
    fn hurt_by_dual(&mut self, d: &Dual, hit: PendingGrabDamage) {
        let is_ki = self.is_ki_dual(d.owner, d.slot);
        let f = &mut self.fighters[d.target];
        let rates = &f.stats.defense_scale;
        let rate = if is_ki {
            rates.ki_blast_super
        } else {
            rates.strike_super
        };
        let damage =
            calc_damage(d.damage, hit.amount.abs(), f.stats.defense) * rate * f.assisted.defence;
        if damage <= 0.0 {
            return;
        }
        f.stats.last_attacker = Some(d.owner);
        if hit.amount < 0.0 {
            f.stats
                .apply_damage_without_ko(&mut f.health, f.max_health, damage, true);
        } else {
            f.take_damage(damage, 0.0, true);
        }
        let stats = &mut f.stats;
        stats.last_damage = damage;
        if stats.combo_count >= 1 {
            stats.combo_damage += damage;
        } else {
            stats.combo_damage = damage;
        }
        if !hit.no_combo {
            stats.combo_count += 1;
        }
    }

    /// `UpdateCounter`: whether the computer is busy with an offer instead of
    /// its usual thoughts. Three times, a quarter of the time apart, it decides
    /// to join nine times out of ten, unless it is in the middle of something.
    pub(crate) fn answers_dual(&mut self, me: usize) -> bool {
        const TIMES: u8 = 3;
        const LONGEST_DELAY: f32 = 30.0;
        let offer = self
            .duals
            .iter()
            .find(|d| d.stage == Stage::Offer && d.can_join.contains(&me));
        let Some((elapsed, frames)) = offer.map(|d| (d.elapsed, d.frames)) else {
            let part = &mut self.fighters[me].dual;
            (part.thoughts, part.answer) = (0, None);
            return false;
        };
        let f = &mut self.fighters[me];
        let is_idle = matches!(
            f.state.id as i32,
            0x01 | 0x02 | 0x03 | 0x05..=0x0a | 0x0d | 0x15
        );
        if let Some(wait) = f.dual.answer {
            if wait > 0.0 {
                f.dual.answer = Some(wait - 1.0);
                return is_idle;
            }
            f.dual.answer = None;
            if is_idle {
                f.command.inject_input(buttons::GUARD | buttons::HEAVY, 0);
            }
            return is_idle;
        }
        let next = f32::from(f.dual.thoughts + 1) * 0.25 * frames;
        if f.dual.thoughts >= TIMES || elapsed < next {
            return false;
        }
        f.dual.thoughts += 1;
        if !is_idle || self.rng.next_u32() % 100 >= 90 {
            return false;
        }
        let longest = ((frames - elapsed) * 0.8).min(LONGEST_DELAY) as u32;
        let delay = self.rng.next_u32() % longest.max(1);
        self.fighters[me].dual.answer = Some(delay as f32);
        true
    }
}

impl Dual {
    /// The first blow of `owner` has hit `target`, and these allies can join for
    /// so many ticks.
    pub fn offer([owner, target]: [usize; 2], slot: u8, can_join: Vec<usize>, frames: f32) -> Self {
        Self {
            stage: Stage::Offer,
            owner,
            target,
            partner: None,
            slot,
            can_join,
            elapsed: 0.0,
            frames,
            speed: 0.0,
            damage: 0.0,
        }
    }

    /// How much of the time to join is over (`UpdateHud`).
    fn progress(&self) -> f32 {
        let all = (self.frames - BANNER_LEAD).max(1.0);
        1.0 - ((self.frames - self.elapsed) / all).clamp(0.0, 1.0)
    }
}

/// Some transformations rule it out, those of giants and of Power Pole Pro.
fn may_take_part(f: &Fighter) -> bool {
    const LIVES_ON_STAMINA: i16 = kind::LIVES_ON_STAMINA_UNBROKEN;
    !f.form()
        .is_some_and(|form| matches!(form.kind(), kind::ON_POLE | kind::GIANT | LIVES_ON_STAMINA))
}

#[cfg(test)]
mod tests {
    use toki_formats::bac::{
        BacBcmCallback, BacDualSkill, BacEntry, BacFile, BacFunction, BacItemHeader, BacTypeItems,
    };
    use toki_formats::combination::Combinations;

    use super::*;
    use crate::command::BcmSet;
    use crate::damage::tests::{build_bdm, write_sub};
    use crate::input::PlayerInput;
    use crate::mob_action::SkillInfo;
    use crate::pad::PadLayout;
    use crate::rollback::SyncTest;
    use crate::scenario::{BcmSpec, build_bcm, demo_bac, demo_bac_set, demo_hitbox};
    use crate::{BacSet, FlickAssist, Team};

    const SLOT: usize = 4;
    const MODIFIERS: u32 = buttons::SKILL_MOD | buttons::ULT_MOD;
    const START: u32 = MODIFIERS | buttons::LIGHT;
    const STRIKE: u32 = buttons::GUARD | buttons::HEAVY;
    const NEUTRAL: PlayerInput = PlayerInput {
        buttons: 0,
        stick_x: 0,
        stick_y: 0,
        camera_yaw: 0,
    };

    fn hdr(start_time: i16, duration: i16) -> BacItemHeader {
        BacItemHeader {
            start_time,
            duration,
            unk04: 0,
            cond_flags: 0,
        }
    }

    fn clip(frames: i16) -> BacTypeItems {
        let BacTypeItems::Animation(mut items) = demo_bac().entries[0].types[0].clone() else {
            unreachable!()
        };
        items[0].hdr = hdr(0, frames);
        items[0].frame_end = frames;
        BacTypeItems::Animation(items)
    }

    fn entry(index: usize, types: Vec<BacTypeItems>) -> BacEntry {
        BacEntry {
            index,
            flags: 0,
            unk06: 0,
            types,
        }
    }

    fn functions(list: &[(i16, u16, f32)]) -> BacTypeItems {
        let item = |&(start, func_type, amount)| BacFunction {
            hdr: hdr(start, 1),
            func_type,
            unk0a: 0,
            params: [amount, 0.0, 0.0, 0.0, 0.0],
        };
        BacTypeItems::Function(list.iter().map(item).collect())
    }

    /// 1 follows 0 and 11 follows 10. 21 moves the two and goes on to 22,
    /// where the target ends up lying.
    fn skill_bac() -> BacFile {
        let window = BacTypeItems::BcmCallback(vec![BacBcmCallback {
            hdr: hdr(19, 1),
            cancel_flags: 0x404,
        }]);
        let side = |who, x| BacDualSide {
            bone: 0,
            who,
            moved_bone: 0,
            offset: [x, 0.0, -6.0],
        };
        let item = BacDualSkill {
            hdr: hdr(0, 30),
            flags: item_flags::SIDE_A | item_flags::SIDE_B,
            sides: [side(1, 1.0), side(3, -1.0)],
            next: -1,
            end: 0,
        };
        let goes_on = |start, next, end| BacDualSkill {
            hdr: hdr(start, 10),
            flags: item_flags::AT_END,
            next,
            end,
            ..item
        };
        let calls = functions(&[(0, 0x3a, 0.0), (5, 0x3b, 0.0), (20, 0x02, -50.0)]);
        let hurts = functions(&[(3, 0x02, -50.0)]);
        let mut entries: Vec<_> = (0..23).map(|i| entry(i, Vec::new())).collect();
        entries[0].types = vec![clip(20), window.clone()];
        let split = BacTypeItems::Function(vec![BacFunction {
            hdr: hdr(5, 20),
            func_type: crate::mob_action::functions::SPLIT,
            unk0a: 0,
            params: [4.0, 0.5, 0.0, 0.0, 0.25],
        }]);
        entries[1].types = vec![clip(40), split.clone()];
        entries[10].types = vec![clip(20), window];
        entries[11].types = vec![clip(40), split];
        entries[20].types = vec![clip(200)];
        entries[21].types = vec![
            clip(40),
            calls,
            BacTypeItems::DualSkill(vec![item, goes_on(30, 22, 0)]),
        ];
        entries[22].types = vec![
            clip(20),
            hurts,
            BacTypeItems::DualSkill(vec![goes_on(0, -1, 2)]),
        ];
        BacFile {
            entries,
            ..demo_bac()
        }
    }

    fn skill() -> DualSkill {
        DualSkill {
            code: "TWO".into(),
            id: 7,
            owner_action: 0,
            partner_action: 10,
            flight_action: 20,
            target_action: 21,
            partners: vec![2],
        }
    }

    /// Two allies and their opponent, who stands in front of the first.
    fn world() -> BattleWorld {
        // The first blow throws for 220 ticks, the second one far.
        let bdm = build_bdm(2, |id, _, raw| {
            let speed = [0.3, 0.8][id];
            write_sub(raw, 1, 100, 0, 0.0, 0.0, 0, 0, [0.0, 0.02, speed], 0.0, 0);
            raw[..2].copy_from_slice(&damage_type::BLOW_B.to_le_bytes());
            raw[0x4E..0x50].copy_from_slice(&220i16.to_le_bytes());
        });
        let mut bac = demo_bac();
        let blow = |action: i32, bdm: u16| {
            let mut hit = demo_hitbox(0);
            hit.hdr = hdr(5, 4);
            hit.bdm_entry_id = bdm;
            hit.bone_index = 0;
            hit.params[3] = 3.0;
            entry(
                action as usize,
                vec![clip(30), BacTypeItems::Hitbox(vec![hit])],
            )
        };
        for i in bac.entries.len()..=JOIN_ACTION as usize {
            bac.entries.push(entry(i, Vec::new()));
        }
        bac.entries[START_ACTION as usize] = blow(START_ACTION, 0);
        bac.entries[JOIN_ACTION as usize] = blow(JOIN_ACTION, 1);
        // The demo has its shared actions in the other file.
        let mut cmn = demo_bac_set().slots[slot::CMN].clone().unwrap();
        for i in cmn.entries.len()..=WAIT_ACTION as usize {
            cmn.entries.push(entry(i, Vec::new()));
        }
        cmn.entries[WAIT_ACTION as usize].types = vec![clip(60)];

        let commands = build_bcm(&[
            BcmSpec {
                child: Some(1),
                ..Default::default()
            },
            BcmSpec {
                buttons: STRIKE,
                receiver: RECEIVER_JOIN,
                bac: JOIN_ACTION as i16,
                ..Default::default()
            },
        ]);
        let skill_commands = build_bcm(&[
            BcmSpec {
                child: Some(1),
                ..Default::default()
            },
            BcmSpec {
                buttons: buttons::ULT1,
                receiver: RECEIVER_START,
                sibling: Some(2),
                child: Some(3),
                ..Default::default()
            },
            BcmSpec {
                receiver: RECEIVER_START,
                bac: 10,
                child: Some(4),
                ..Default::default()
            },
            BcmSpec {
                bac: 1,
                ..Default::default()
            },
            BcmSpec {
                bac: 11,
                ..Default::default()
            },
        ]);
        let duals = Arc::new(Combinations {
            start_price: Price::Ki(300),
            join_price: Price::Stamina(100),
            skills: vec![skill()],
            sets: Vec::new(),
        });
        let mut w = BattleWorld::new_battle(&[Team::Alpha, Team::Alpha, Team::Beta]);
        for (i, f) in w.fighters.iter_mut().enumerate() {
            let mut set = demo_bac_set();
            set.slots[slot::CHARA] = Some(bac.clone());
            set.slots[slot::CMN] = Some(cmn.clone());
            set.chara_bdm = Some(bdm.clone());
            set.duals = Some(Arc::clone(&duals));
            set.chara_id = Some(i as u32 + 1);
            let mut bcm = BcmSet::with_base(commands.clone());
            if i == 0 {
                set.slots[slot::SKILL0 + SLOT] = Some(skill_bac());
                set.skill_info[SLOT] = Some(SkillInfo {
                    dual: Some(DualMove::new(&skill(), Some(&skill_commands))),
                    ..Default::default()
                });
                bcm.skills[SLOT] = Some(skill_commands.clone());
            } else {
                set.known_duals = vec![7];
            }
            f.set_bac(Arc::new(set));
            f.set_bcm(Arc::new(bcm));
            f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
            f.ki = 300.0;
            f.max_ki = 500.0;
            f.stamina = 300.0;
            f.position =
                Vec3::Y * FIGHTER_HALF_HEIGHT + [Vec3::ZERO, Vec3::X * 20.0, Vec3::NEG_Z][i];
            f.facing = [Vec3::NEG_Z, Vec3::NEG_X, Vec3::Z][i];
        }
        w.dual_places = Arc::new([SpawnTransform {
            position: Vec3::new(5.0, 6.0, -25.0),
            forward: Vec3::X,
        }]);
        w
    }

    fn state(w: &BattleWorld, i: usize) -> MobStateId {
        w.fighters[i].state.id
    }

    fn press(who: usize, buttons: u32) -> [PlayerInput; 3] {
        let mut inputs = [NEUTRAL; 3];
        inputs[who].buttons = buttons;
        inputs
    }

    /// Runs until `done`, or fails after `most` ticks.
    fn until(w: &mut BattleWorld, most: u32, done: impl Fn(&BattleWorld) -> bool) -> u32 {
        for tick in 0..most {
            if done(w) {
                return tick;
            }
            w.step(&[NEUTRAL; 3]);
        }
        panic!(
            "still {:?} after {most} ticks",
            [0, 1, 2].map(|i| state(w, i))
        );
    }

    /// The first blow has hit.
    fn offered() -> BattleWorld {
        let mut w = world();
        w.step(&press(0, MODIFIERS));
        w.step(&press(0, START));
        until(&mut w, 20, |w| !w.duals.is_empty());
        w
    }

    /// The second one too. The ally is set beside the target, where the
    /// character's own action would take it.
    fn joined() -> BattleWorld {
        let mut w = offered();
        until(&mut w, 80, |w| w.fighters[1].dual.can_join);
        w.fighters[1].position = w.fighters[2].position + Vec3::NEG_Z * 3.0;
        w.step(&press(1, STRIKE));
        for _ in 0..20 {
            if w.duals.first().is_some_and(|d| d.stage == Stage::Flight) {
                return w;
            }
            w.fighters[1].position = w.fighters[2].position + Vec3::NEG_Z * 2.0;
            w.step(&[NEUTRAL; 3]);
        }
        panic!("nobody joined: {:?}", [0, 1, 2].map(|i| state(&w, i)));
    }

    #[test]
    fn the_first_blow_throws_the_target_and_waits() {
        let w = offered();
        assert_eq!(state(&w, 0), MobStateId::DualStarterWait);
        assert_eq!(state(&w, 2), MobStateId::DualStarterDamage);
        assert!(w.fighters[0].ki < 10.0, "{}", w.fighters[0].ki);
        assert_eq!(w.fighters[2].health, w.fighters[2].max_health);
        assert_eq!(w.dual_banner(0).unwrap().kind, BannerKind::Waiting);
        assert_eq!(w.dual_banner(1).unwrap().kind, BannerKind::CanJoin);
        assert_eq!(w.dual_banner(2), None);
    }

    #[test]
    fn an_action_can_come_twice_before_the_next() {
        let command = |bac, child| BcmSpec {
            bac,
            child,
            ..Default::default()
        };
        let commands = build_bcm(&[
            command(-1, Some(1)),
            command(0, Some(2)),
            command(3, Some(3)),
            command(3, Some(4)),
            command(4, None),
        ]);
        let chain = DualMove::new(&skill(), Some(&commands));
        let (mut at, mut played) = ((0, 0), vec![0]);
        while let Some(next) = chain.after(at.0, at.1) {
            at = (next.to, i32::from(next.next));
            played.push(at.1);
            assert!(played.len() < 10, "{played:?}");
        }
        assert_eq!(played, [0, 3, 3, 4]);
    }

    #[test]
    fn without_an_ally_it_is_an_ordinary_hit() {
        for alone in [0, 1] {
            let mut w = world();
            if alone == 0 {
                w.fighters[1].stats.ko = true;
            } else {
                // It doesn't know this one.
                let mut set = BacSet::clone(w.fighters[1].mob_action.bac());
                set.known_duals.clear();
                w.fighters[1].set_bac(Arc::new(set));
            }
            w.step(&press(0, MODIFIERS));
            w.step(&press(0, START));
            until(&mut w, 20, |w| {
                w.fighters[2].health < w.fighters[2].max_health
            });
            assert!(w.duals.is_empty());
            assert_eq!(state(&w, 0), MobStateId::Skill);
        }
    }

    #[test]
    fn it_needs_the_ki() {
        let mut w = world();
        w.fighters[0].ki = 200.0;
        w.step(&press(0, MODIFIERS));
        w.step(&press(0, START));
        for _ in 0..20 {
            w.step(&[NEUTRAL; 3]);
        }
        assert_ne!(
            state(&w, 0),
            MobStateId::Skill,
            "{}",
            w.fighters[0].mob_action.action_id()
        );
        assert!(w.duals.is_empty());
    }

    #[test]
    fn everyone_goes_on_when_nobody_joins() {
        let mut w = offered();
        // Guard + Heavy does nothing before there is an offer to take.
        w.step(&press(1, STRIKE));
        assert_ne!(state(&w, 1), MobStateId::Skill);
        let ticks = until(&mut w, 400, |w| w.duals.is_empty());
        assert!(ticks > 30, "{ticks}");
        until(&mut w, 200, |w| {
            !state(w, 0).is_dual() && !state(w, 2).is_dual()
        });
        assert_eq!(w.fighters[2].health, w.fighters[2].max_health);
    }

    #[test]
    fn a_hit_from_outside_ends_the_offer() {
        let mut w = offered();
        w.fighters[0].change_state(MobStateId::Damage);
        w.step(&[NEUTRAL; 3]);
        assert!(w.duals.is_empty());
        assert!(w.fighters[2].dual.is_over);
    }

    #[test]
    fn the_second_blow_leads_to_the_attack() {
        let mut w = joined();
        assert!(w.fighters[1].stamina < 300.0, "{}", w.fighters[1].stamina);
        assert_eq!(state(&w, 0), MobStateId::DualOwnerWait);
        assert_eq!(state(&w, 1), MobStateId::DualPartnerWait);
        assert_eq!(state(&w, 2), MobStateId::DualTargetFlight);
        assert!(w.fighters[2].is_invincible());

        until(&mut w, 120, |w| state(w, 2) == MobStateId::DualTarget);
        let feet = w.fighters[2].feet();
        assert!(feet.distance(Vec3::new(5.0, 6.0, -25.0)) < 1.0, "{feet}");
        // The two stand in front of the target, side by side.
        for _ in 0..15 {
            w.step(&[NEUTRAL; 3]);
        }
        let target = w.fighters[2].position;
        for (i, side) in [(0, 1.0), (1, -1.0)] {
            let f = &w.fighters[i];
            assert!(f.dual.started, "{i}");
            let way = w.fighters[2].orientation().transpose() * (f.position - target);
            assert!(way.distance(Vec3::new(side, 0.0, -6.0)) < 0.1, "{i}: {way}");
        }
        until(&mut w, 30, |w| {
            w.fighters[0].mob_action.action_id() % 100 == 1
                && w.fighters[1].mob_action.action_id() % 100 == 11
        });
        until(&mut w, 60, |w| state(w, 2) == MobStateId::Down);
        let hurt = w.fighters[2].max_health - w.fighters[2].health;
        assert!(hurt > 0.0);
        assert_eq!(w.fighters[2].stats.last_attacker, Some(0));
        until(&mut w, 120, |w| w.duals.is_empty());
        until(&mut w, 5, |w| (0..2).all(|i| !state(w, i).is_dual()));
        for f in &w.fighters {
            assert_eq!(f.dual, DualPart::default());
            assert!(f.chara_collision && !f.mob_action.is_borrowing_bac());
        }
    }

    #[test]
    fn the_attack_splits_the_picture_of_the_two() {
        use crate::{CameraOptions, CameraStick, CameraSystem};
        let mut w = joined();
        let watch = |player| {
            let mut camera = CameraSystem::new(CameraOptions::default());
            camera.reset(&w.seen_by(player));
            camera
        };
        let mut cameras = [0, 1, 2].map(watch);
        let mut frames = [0; 3];
        while !w.duals.is_empty() {
            w.step(&[NEUTRAL; 3]);
            for (i, camera) in cameras.iter_mut().enumerate() {
                camera.update(&w.seen_by(i), &CameraStick::default());
                let Some((split, [left, right])) = camera.split(&w, i) else {
                    continue;
                };
                // Whoever began it is on the left of both.
                assert_eq!((left.0, right.0, split.angle), (0, 1, 4.0));
                assert_eq!(split.elapsed, frames[i]);
                frames[i] += 1;
                assert!(left.1.position.distance(right.1.position) > 0.5);
            }
        }
        // The action of the target does not split its picture.
        assert_eq!(frames, [20, 20, 0]);
    }

    #[test]
    fn it_cannot_knock_out_and_grows_with_lost_health() {
        let hurt = |health: f32| {
            let mut w = joined();
            for f in &mut w.fighters[..2] {
                f.health = f.max_health * health;
            }
            w.dual_damage(0, 1, SLOT as u8)
        };
        assert!((hurt(0.5) / hurt(1.0) - 1.0 / 0.6).abs() < 1e-3);
        let mut w = joined();
        w.fighters[2].health = 1.0;
        until(&mut w, 300, |w| w.duals.is_empty());
        assert!(!w.fighters[2].stats.ko);
    }

    #[test]
    fn a_target_without_a_place_stays_where_it_is() {
        let mut w = offered();
        w.dual_places = Arc::default();
        assert_eq!(w.place_for_dual(2), None);
        let mut w = joined();
        w.fighters[2].dual.flight = None;
        until(&mut w, 3, |w| state(w, 2) == MobStateId::DualTarget);
    }

    #[test]
    fn the_place_is_at_middle_distance_if_there_is_one() {
        let mut w = world();
        let from = w.fighters[2].middle();
        let place = |z: f32| SpawnTransform {
            position: from + Vec3::Z * z,
            forward: Vec3::Z,
        };
        let mut found = |places: &[f32]| {
            w.dual_places = places.iter().map(|&z| place(z)).collect();
            (w.place_for_dual(2).unwrap().position - from).z.round()
        };
        assert_eq!(found(&[5.0, 35.0, 25.0, 50.0]), 25.0);
        assert_eq!(found(&[5.0, 15.0, 50.0]), 15.0);
        assert_eq!(found(&[60.0, 50.0]), 50.0);
    }

    #[test]
    fn the_computer_joins_unless_it_is_busy() {
        let mut joined = 0;
        for seed in 0..40 {
            let mut w = offered();
            w.rng = crate::rng::EmRandom::new(seed + 1);
            let mut answers = false;
            while !w.duals.is_empty() && !answers {
                w.answers_dual(1);
                w.step(&[NEUTRAL; 3]);
                answers = w.fighters[1].dual.blow == Some(DualBlow::Join);
            }
            joined += u32::from(answers);
        }
        assert!(joined > 35, "{joined}");

        let mut w = offered();
        while !w.duals.is_empty() {
            w.fighters[1].state.id = MobStateId::Damage;
            assert!(!w.answers_dual(1));
            w.step(&[NEUTRAL; 3]);
        }
    }

    #[test]
    fn it_survives_rollback() {
        let mut test = SyncTest::new(world(), 8);
        let mut stages = Vec::new();
        for tick in 0..500 {
            let ally = &test.state().fighters[1];
            let inputs = match tick {
                0 => press(0, MODIFIERS),
                1 => press(0, START),
                _ if ally.dual.can_join && ally.state.id != MobStateId::Skill => press(1, STRIKE),
                _ => [NEUTRAL; 3],
            };
            test.advance(&inputs).unwrap();
            let stage = test.state().duals.first().map(|d| d.stage);
            if stages.last() != Some(&stage) {
                stages.push(stage);
            }
        }
        assert!(stages.contains(&Some(Stage::Offer)), "{stages:?}");

        let mut test = SyncTest::new(joined(), 8);
        for _ in 0..300 {
            test.advance(&[NEUTRAL; 3]).unwrap();
        }
        assert!(test.state().duals.is_empty());
    }
}
