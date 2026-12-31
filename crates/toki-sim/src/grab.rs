//! Melee grab / throw system (`MobGrab`, `MobShareStateLockSkill`,
//! `MobShareStateLockSkillDamage`, and `HitCheck` grab resolution).
//!
//! Ported from `dbxv2_slop_decomp`:
//! - `MobGrab.h` / `MobGrab.cpp` (`0x14010d2d0..0x14010ddc0`): bone-to-bone
//!   attachment (`MoveTogether`), hold drop (`DropHolds`), linked action
//!   completion (`Update`), and wall-avoidance leader flip (`m_byWalldc`).
//! - `HitCheck.cpp` (`0x14014b5b0`): grab hit resolution before normal hits,
//!   mutual-grab cancel, nearest-attacker selection, and `MobGrabPlan`
//!   construction from BCM `aux_22[2..=3]`.
//! - `Mob::vf71` (`mob_decomp.cpp:11621`): grab candidate filtering
//!   (invincibility, lock-on target check, `BDM damage_type == 0x0a`).
//! - `MobAction::vf27` (`MobAction.cpp:3280`): BAC Type `0x11` `ThrowHandler`.
//! - `MobAction::vf21` (`MobAction.cpp:4406`): BAC Function `0x02` grab damage
//!   and `0x0b` ukemi lockout timer.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::bdm::damage_type;
use toki_formats::chara_stats::HitRates;

use crate::checksum::{Checksum, StateHasher};
use crate::damage::ResolvedHit;
use crate::hit::{HitResult, item_flags};
use crate::mob_state::MobStateId;
use crate::mob_stats::calc_damage;
use crate::super_soul::SoulHit;
use crate::terrain::Terrain;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, FIXED_DT};

/// `MobGrabHold` flag bits (`MobGrab.h` / `MobAction::vf27`).
pub mod hold_flags {
    /// Attach victim 0 to the attacker's bone.
    pub const BIND_0: u32 = 0x1;
    /// Attach victim 1 (multi-victim throws; unused in 1v1).
    pub const BIND_1: u32 = 0x2;
    /// Snap immediately without blending (`kNoBlend`).
    pub const NO_BLEND: u32 = 0x40;
    /// Victim leads and attacker moves to victim's bone (`kVictimLeads`).
    pub const VICTIM_LEADS: u32 = 0x1_0000;
    /// Taller reach leads, no blend (`kByReach`).
    pub const BY_REACH: u32 = 0x2_0000;
    /// Taller height leads, no blend (`kByHeight`).
    pub const BY_HEIGHT: u32 = 0x4_0000;
    /// Keep current pitch instead of zeroing (`kKeepPitch`).
    pub const KEEP_PITCH: u32 = 0x8_0000;
    /// Rotate offset by leader's body orientation instead of bone axes (`kTurnByMotion`).
    pub const TURN_BY_MOTION: u32 = 0x10_0000;
    /// Reject attachment move if blocked by stage geometry (`kStopAtWall`).
    pub const STOP_AT_WALL: u32 = 0x40_0000;
    /// Taller reach leads, with blend (`kByReachSmooth`).
    pub const BY_REACH_SMOOTH: u32 = 0x80_0000;
    /// Taller height leads, with blend (`kByHeightSmooth`).
    pub const BY_HEIGHT_SMOOTH: u32 = 0x100_0000;
}

/// `MobGrab` step flags (`MobGrab.h` / `MobShareStateLockSkill.cpp` / `MobAction::vf27`).
pub mod step_flags {
    /// Reverse facing when the current step finishes (`LOCK_STEP_TURN_AROUND`).
    pub const TURN_AROUND: u32 = 0x4;
    /// Set ground knockdown posture to 1 (on back, `LOCK_STEP_READY1`).
    pub const READY1: u32 = 0x8;
    /// Set ground knockdown posture to 2 (face down, `LOCK_STEP_READY2`).
    pub const READY2: u32 = 0x10;
    /// Reset motion blend on step transition (`LOCK_STEP_RESET_MOTION`).
    pub const RESET_MOTION: u32 = 0x20;
    /// Step ends when the grab partner lands (`kEndVictimLanded`).
    pub const END_VICTIM_LANDED: u32 = 0x80;
    /// Step ends when this fighter lands (`kEndLanded`).
    pub const END_LANDED: u32 = 0x100;
    /// Step ends when the current animation finishes (`kEndAction`).
    pub const END_ACTION: u32 = 0x200;
    /// Any of the three step-end trigger flags.
    pub const END_MASK: u32 = END_VICTIM_LANDED | END_LANDED | END_ACTION;
    /// Re-enable fighter-vs-fighter collision on both grab participants (`0x800`).
    pub const RESTORE_COLLISION: u32 = 0x800;
    /// Launch victim toward attacker's lock-on target (`LOCK_STEP_THROW_AT_TARGET`).
    pub const THROW_AT_TARGET: u32 = 0x8000;
}

/// `BacThrowHandler::end_state` (`MobGrab::m_endStateb4`) when `next_action < 0`.
pub mod end_state {
    pub const FW: u16 = 0;
    pub const BOUND: u16 = 1;
    pub const DOWN: u16 = 2;
}

/// Active bone-to-bone attachment (`MobGrabHold`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GrabHold {
    pub active: bool,
    pub attacker_bone: u16,
    pub victim_bone: u16,
    pub offset: Vec3,
    pub flags: u32,
}

impl Checksum for GrabHold {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            active,
            attacker_bone,
            victim_bone,
            offset,
            flags,
        } = self;
        active.checksum(h);
        attacker_bone.checksum(h);
        victim_bone.checksum(h);
        offset.checksum(h);
        flags.checksum(h);
    }
}

/// Direct damage queued by BAC Type `0x0F` Function `0x02` (`MobAction::vf21`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingGrabDamage {
    /// Negative deals damage as well, but cannot knock out: the hits of a
    /// throw before its last one.
    pub amount: f32,
    /// `item.params[1]`: does not count as a hit of the combo.
    pub no_combo: bool,
    /// `item.params[2] as i32`: `2` = blast/ki scaling, otherwise melee/blow scaling.
    pub kind: i32,
}

impl Checksum for PendingGrabDamage {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            amount,
            no_combo,
            kind,
        } = self;
        amount.checksum(h);
        no_combo.checksum(h);
        kind.checksum(h);
    }
}

/// Per-fighter grab / lock-skill state (`Mob::m_sub_a10` + `MobShareStateLockSkill*` members).
#[derive(Debug, Clone, PartialEq)]
pub struct GrabState {
    /// Index in `BattleWorld::fighters` of the grabbing attacker.
    pub attacker_idx: Option<usize>,
    /// Stable fighter id of the grabbing attacker (used by renderer for borrowed EAN).
    pub attacker_id: Option<u32>,
    /// Index in `BattleWorld::fighters` of the grabbed victim.
    pub victim_idx: Option<usize>,
    /// Initial BAC action id for the attacker (`MobGrabPlan::m_attackerAction20`).
    pub attacker_action: i32,
    /// Initial BAC action id for the victim (`MobGrabPlan::m_victimActions28[0]`).
    pub victim_action: i32,
    /// Active bone-to-bone hold (`m_holds50[0]`).
    pub hold: GrabHold,
    /// Next linked BAC action id (`m_nextActionb0`), or `< 0` to exit grab state.
    pub next_action: i32,
    /// State to enter when `next_action < 0` (`m_endStateb4`: 0=Fw, 1=Bound, 2=Down).
    pub end_state: u16,
    /// Active `ThrowHandler` step flags (`m_stepFlagsb8`).
    pub step_flags: u32,
    /// Starting world position for grounded attachment blend (`m_blendFromc0`).
    pub blend_from: Vec3,
    /// Grounded attachment blend progress `0.0..=1.0` (`m_blendd0`).
    pub blend: f32,
    /// Ukemi / recovery lock duration set by BAC Functions `0x0B`, `0x50` and
    /// `0x54` (`m_stunFramesd4`).
    pub stun_frames: f32,
    /// Pending application flag for `stun_frames` (`m_applyStund8`).
    pub apply_stun: bool,
    /// Frames until an evasive skill can end this throw for the one held
    /// (`Mob +0x1f3c`), once BAC Function `0x50` allows it (`+0x1f40`).
    /// Without the function it never can.
    pub evasive_lock: Option<f32>,
    /// Attacker started the basic throw facing a wall within 1.5 m (`m_byWalldc`).
    pub by_wall: bool,
    /// Victim's facing before entering `LockSkillDamage` (`m_startDir40`).
    pub start_dir: Vec3,
    /// Whether `LockSkillDamage` reached release / normal exit (`m_released50`).
    pub released: bool,
    /// Frames elapsed inside `LockSkillDamage` (`m_time54`).
    pub lock_time: f32,
    /// Whether the default 60-frame recovery lock has been applied (`m_stunSet28`).
    pub stun_set: bool,
    /// Whether `stun_frames` from BAC Function `0x0B` has been applied (`m_stunApplied2c`).
    pub stun_applied: bool,
    /// Updated each tick by `BattleWorld::update_grabs` for `END_VICTIM_LANDED`.
    pub partner_landed: bool,
    /// Updated each tick by `BattleWorld::update_grabs` (`IsTargetMobAlive`).
    pub partner_alive: bool,
    /// Queued grab damage from BAC Function `0x02`, applied in `update_grabs`.
    pub pending_damage: Option<PendingGrabDamage>,
    /// Queued collision restore on partner from `ThrowHandler` `flags & 0x800`.
    pub restore_partner_collision: bool,
    /// `Mob +0x54 & 0x40`: currently moved by `MoveTogether`.
    pub attached: bool,
}

impl Default for GrabState {
    fn default() -> Self {
        Self {
            attacker_idx: None,
            attacker_id: None,
            victim_idx: None,
            attacker_action: -1,
            victim_action: -1,
            hold: GrabHold::default(),
            next_action: -1,
            end_state: end_state::FW,
            step_flags: 0,
            blend_from: Vec3::ZERO,
            blend: 0.0,
            stun_frames: -1.0,
            apply_stun: false,
            evasive_lock: None,
            by_wall: false,
            start_dir: Vec3::NEG_Z,
            released: false,
            lock_time: 0.0,
            stun_set: false,
            stun_applied: false,
            partner_landed: false,
            partner_alive: true,
            pending_damage: None,
            restore_partner_collision: false,
            attached: false,
        }
    }
}

impl GrabState {
    /// `MobGrab::ClearStep` (`MobGrab.cpp:41`).
    pub fn clear_step(&mut self) {
        self.next_action = -1;
        self.end_state = end_state::FW;
        self.step_flags = 0;
        self.blend_from = Vec3::ZERO;
        self.blend = 0.0;
    }

    /// BAC Function `0x50`: evasive skills are locked for this many frames,
    /// or for the whole throw if it is 0 (`Mob::vf57`).
    pub fn allow_evasive_after(&mut self, frames: f32) {
        self.evasive_lock = Some(if frames > 0.0 { frames } else { f32::INFINITY });
    }

    /// `MobGrab::ClearHolds` (`MobGrab.cpp:27`).
    pub fn clear_holds(&mut self) {
        self.hold = GrabHold::default();
        self.attached = false;
    }

    /// `MobGrab::SetHoldInline` (`MobGrab.cpp:198`).
    pub fn set_hold(&mut self, attacker_bone: u16, victim_bone: u16, offset: Vec3, flags: u32) {
        self.hold = GrabHold {
            active: true,
            attacker_bone,
            victim_bone,
            offset,
            flags,
        };
    }

    /// Clears all per-grab transient state when leaving `LockSkill` / `LockSkillDamage`.
    pub fn clear_on_exit(&mut self) {
        self.clear_holds();
        self.clear_step();
        self.attacker_idx = None;
        self.attacker_id = None;
        self.victim_idx = None;
        self.attacker_action = -1;
        self.victim_action = -1;
        self.stun_frames = -1.0;
        self.apply_stun = false;
        self.by_wall = false;
        self.partner_landed = false;
        self.partner_alive = true;
        self.pending_damage = None;
        self.restore_partner_collision = false;
    }
}

impl Checksum for GrabState {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            attacker_idx,
            attacker_id,
            victim_idx,
            attacker_action,
            victim_action,
            hold,
            next_action,
            end_state,
            step_flags,
            blend_from,
            blend,
            stun_frames,
            apply_stun,
            evasive_lock,
            by_wall,
            start_dir,
            released,
            lock_time,
            stun_set,
            stun_applied,
            partner_landed,
            partner_alive,
            pending_damage,
            restore_partner_collision,
            attached,
        } = self;
        attacker_idx.checksum(h);
        attacker_id.checksum(h);
        victim_idx.checksum(h);
        attacker_action.checksum(h);
        victim_action.checksum(h);
        hold.checksum(h);
        next_action.checksum(h);
        end_state.checksum(h);
        step_flags.checksum(h);
        blend_from.checksum(h);
        blend.checksum(h);
        stun_frames.checksum(h);
        apply_stun.checksum(h);
        evasive_lock.checksum(h);
        by_wall.checksum(h);
        start_dir.checksum(h);
        released.checksum(h);
        lock_time.checksum(h);
        stun_set.checksum(h);
        stun_applied.checksum(h);
        partner_landed.checksum(h);
        partner_alive.checksum(h);
        pending_damage.checksum(h);
        restore_partner_collision.checksum(h);
        attached.checksum(h);
    }
}

impl BattleWorld {
    /// Resolves grab hits (`damage_type::GRAB`) before normal damage hits
    /// (`HitCheck.cpp:117..212`, `Mob::vf71`).
    ///
    /// Returns a per-fighter mask of participants grabbed this tick (both
    /// attacker and victim), which normal hit resolution skips.
    pub(crate) fn resolve_grab_hits(&mut self) -> Vec<bool> {
        let n = self.fighters.len();
        let mut grabbed = vec![false; n];
        if self.hits.is_empty() {
            return grabbed;
        }

        // 1. Collect valid grab candidates per victim (`Mob::vf71`).
        let mut candidates: Vec<Vec<(usize, HitResult)>> = vec![Vec::new(); n];
        for hit in &self.hits {
            let attacker_idx = hit.attacker;
            let victim_idx = hit.victim;
            if attacker_idx >= n || victim_idx >= n || attacker_idx == victim_idx {
                continue;
            }
            if hit.flags & item_flags::GRABBED != 0 {
                continue;
            }
            let attacker = &self.fighters[attacker_idx];
            let victim = &self.fighters[victim_idx];
            if victim.is_invincible()
                || victim.stats.ko
                || victim.state.id.is_lock_skill()
                || attacker.state.id.is_lock_skill()
            {
                continue;
            }
            // Attacker must be locked on to the victim (`Mob::vf71:11708`).
            if self.lock_target_of(attacker_idx) != Some(victim_idx) {
                continue;
            }
            // Must have valid grab follow-up actions from BCM (`aux_22[2..=3]`).
            let Some((atk_act, vic_act)) = attacker.state.skill_grab_actions else {
                continue;
            };
            if atk_act < 0 || vic_act < 0 {
                continue;
            }
            let Some(sub) = self.resolve_sub_entry(hit, victim_idx) else {
                continue;
            };
            if sub.damage_type != damage_type::GRAB {
                continue;
            }
            // Ultra Instinct dodges the throws of everyone's own moves.
            let catches_dodgers = usize::try_from(hit.skill_slot)
                .ok()
                .and_then(|slot| attacker.mob_action.bac().skill_info[slot].as_ref())
                .is_some_and(|skill| skill.catches_dodgers);
            if hit.is_basic() && !catches_dodgers && victim.ready_dodge().is_some() {
                continue;
            }
            // Some armour cannot be grabbed, that of counters above all.
            if !victim.reacts_to(sub.damage_type, sub.flags) {
                continue;
            }
            if !candidates[victim_idx]
                .iter()
                .any(|(a, _)| *a == attacker_idx)
            {
                candidates[victim_idx].push((attacker_idx, hit.clone()));
            }
        }

        // 2. Mutual-grab cancel (`HitCheck.cpp:130..139`): if A grabs B and B
        // grabs A on the same tick, both miss.
        let mut mutual_pairs = Vec::new();
        for a in 0..n {
            for &(b, _) in &candidates[a] {
                if a < b && candidates[b].iter().any(|&(c, _)| c == a) {
                    mutual_pairs.push((a, b));
                }
            }
        }
        for (a, b) in mutual_pairs {
            candidates[a].retain(|&(atk, _)| atk != b);
            candidates[b].retain(|&(atk, _)| atk != a);
        }

        // 3. Pick nearest attacker per victim, ensuring no fighter participates
        // in more than one grab (`RemoveFromGrabs`).
        let mut chosen: Vec<(usize, usize, HitResult)> = Vec::new();
        let mut claimed = vec![false; n];
        for victim_idx in 0..n {
            if claimed[victim_idx] || candidates[victim_idx].is_empty() {
                continue;
            }
            let vpos = self.fighters[victim_idx].position;
            let best = candidates[victim_idx]
                .iter()
                .filter(|(atk, _)| !claimed[*atk])
                .min_by(|(a, _), (b, _)| {
                    let da = self.fighters[*a].position.distance_squared(vpos);
                    let db = self.fighters[*b].position.distance_squared(vpos);
                    da.total_cmp(&db).then_with(|| a.cmp(b))
                })
                .cloned();
            if let Some((attacker_idx, hit)) = best {
                claimed[attacker_idx] = true;
                claimed[victim_idx] = true;
                chosen.push((attacker_idx, victim_idx, hit));
            }
        }

        // 4. Initiate each winning grab (`MobGrab::StartAttack` / `StartHeld`).
        for (attacker_idx, victim_idx, hit) in chosen {
            let Some((attacker_action, victim_action)) =
                self.fighters[attacker_idx].state.skill_grab_actions
            else {
                continue;
            };
            let attacker_pos = self.fighters[attacker_idx].position;
            let attacker_facing = self.fighters[attacker_idx].facing;
            let attacker_airborne = self.fighters[attacker_idx].in_air();
            let attacker_id = self.fighters[attacker_idx].id;
            let attacker_bac = Arc::clone(self.fighters[attacker_idx].mob_action.bac());

            // Only the throw 600 looks for a wall right ahead (`MobGrab::Start`); the victim leads
            // there.
            let by_wall = attacker_action == 600
                && self
                    .terrain
                    .cast_sphere(attacker_pos, attacker_pos + attacker_facing * 1.5, 0.25)
                    .is_some();

            // Set up attacker grab state and enter `LockSkill` (`0x33`).
            {
                let atk = &mut self.fighters[attacker_idx];
                atk.grab = GrabState {
                    attacker_idx: Some(attacker_idx),
                    attacker_id: Some(attacker_id),
                    victim_idx: Some(victim_idx),
                    attacker_action,
                    victim_action,
                    by_wall,
                    partner_alive: true,
                    ..GrabState::default()
                };
                atk.chara_collision = false;
                atk.change_state(MobStateId::LockSkill);
                atk.run_body_items(Some(&self.terrain));
            }

            // Set up victim grab state, borrow attacker's BAC/EAN, match
            // footing and facing, and enter `LockSkillDamage` (`0x34`).
            {
                // Only now, because starting the throw ended the attacker's turn.
                let facing = self.fighters[attacker_idx].facing;
                let vic = &mut self.fighters[victim_idx];
                vic.borrow_bac(Some(attacker_bac));
                let start_dir = vic.facing;
                vic.grab = GrabState {
                    attacker_idx: Some(attacker_idx),
                    attacker_id: Some(attacker_id),
                    victim_idx: Some(victim_idx),
                    attacker_action,
                    victim_action,
                    by_wall,
                    start_dir,
                    partner_alive: true,
                    ..GrabState::default()
                };
                vic.stats.last_attacker = Some(attacker_idx);
                vic.damage.hit_dir = hit.direction;
                vic.chara_collision = false;
                vic.airborne = attacker_airborne;
                vic.air_lock = false;
                vic.pitch = 0.0;
                vic.pitch_to = 0.0;
                vic.change_state(MobStateId::LockSkillDamage);
                // Both clips are made for bodies that face the same way.
                vic.facing = facing;
                vic.turn = 0.0;
                vic.run_body_items(Some(&self.terrain));
            }

            grabbed[attacker_idx] = true;
            grabbed[victim_idx] = true;
            self.resolved_hits.push(ResolvedHit {
                attacker: attacker_idx,
                victim: victim_idx,
                hit_id: hit.hit_id,
                bdm_entry_id: hit.bdm_entry_id as i32,
                damage: 0.0,
                guarded: false,
                just_guarded: false,
                guard_broken: false,
                super_armored: false,
                reflected: false,
                ko: false,
                next_state: Some(MobStateId::LockSkillDamage),
                special: None,
                skill_slot: hit.skill_slot,
                source: (&hit).into(),
            });
        }

        grabbed
    }

    /// Runs per-tick grab mechanics after movement/constrain and before
    /// character collision & hit detection:
    /// 1. Applies queued BAC Function `0x02` grab damage.
    /// 2. Restores partner collision when `ThrowHandler` sets `0x800`.
    /// 3. `MobGrab::DropHolds` on victims whose attacker released the hold.
    /// 4. `MobGrab::MoveTogether` bone-to-bone attachment.
    /// 5. Syncs `partner_landed` and `partner_alive` flags for `LockSkill*`.
    pub(crate) fn update_grabs(&mut self, terrain: &Terrain) {
        let n = self.fighters.len();

        // 1. Apply queued BAC Function 0x02 damage (`MobAction::vf21`).
        for i in 0..n {
            let Some(dmg) = self.fighters[i].grab.pending_damage.take() else {
                continue;
            };
            if dmg.amount == 0.0 {
                continue;
            }
            // `GetBlowFactors` and `GetBlastFactors`: a throw of a skill goes by the skill rates.
            let is_ki = dmg.kind == 2;
            let rate = |rates: &HitRates, slot: i32| match (slot >= 0, is_ki) {
                (false, false) => rates.basic_melee,
                (false, true) => rates.basic_ki_blast,
                (true, false) => rates.strike_super,
                (true, true) => rates.ki_blast_super,
            };
            let slot = self.fighters[i].mob_action.active_skill_slot();
            let attacker = self.fighters[i].grab.attacker_idx.filter(|a| *a < n);
            let (attack, attack_rate) = attacker.map_or((100.0, 1.0), |a| {
                let s = &self.fighters[a].stats;
                let attack = if is_ki { s.attack_ki } else { s.attack_melee };
                let assisted = self.fighters[a].assisted.attack;
                (attack * assisted, rate(&s.attack_scale, slot))
            });
            let what = SoulHit {
                slot,
                is_charged: false,
                is_guarded: false,
            };
            let soul_rate = attacker.map_or(1.0, |a| self.soul_damage_rate(a, i, what));
            let f = &mut self.fighters[i];
            let defence_rate = rate(&f.stats.defense_scale, slot);
            let damage = (calc_damage(attack, dmg.amount.abs(), f.stats.defense)
                * attack_rate
                * defence_rate
                * soul_rate)
                .max(0.0);
            if damage <= 0.0 {
                continue;
            }
            if dmg.amount < 0.0 {
                f.stats
                    .apply_damage_without_ko(&mut f.health, f.max_health, damage, true);
            } else {
                f.take_damage(damage, 0.0, true);
            }

            // The number and the damage of the hits of a combo (`Mob::Damage`).
            let stats = &mut f.stats;
            stats.last_damage = damage;
            if stats.combo_count >= 1 {
                stats.combo_damage += damage;
            } else {
                stats.combo_damage = damage;
            }
            if attacker.is_some() && !dmg.no_combo {
                stats.combo_count += 1;
            }
        }

        // 2. Partner collision restore (`ThrowHandler` flags & 0x800).
        for i in 0..n {
            if !self.fighters[i].grab.restore_partner_collision {
                continue;
            }
            self.fighters[i].grab.restore_partner_collision = false;
            let partner = match self.fighters[i].state.id {
                MobStateId::LockSkill => self.fighters[i].grab.victim_idx,
                MobStateId::LockSkillDamage => self.fighters[i].grab.attacker_idx,
                _ => None,
            };
            if let Some(p) = partner
                && p < n
            {
                self.fighters[p].chara_collision = true;
            }
        }

        // 3. `MobGrab::DropHolds` (`MobGrab.cpp:74`).
        for i in 0..n {
            if self.fighters[i].state.id != MobStateId::LockSkillDamage {
                continue;
            }
            if !self.fighters[i].grab.hold.active {
                continue;
            }
            let attacker_holds = self.fighters[i].grab.attacker_idx.is_some_and(|a| {
                a < n
                    && self.fighters[a].state.id == MobStateId::LockSkill
                    && self.fighters[a].grab.hold.active
            });
            if !attacker_holds {
                self.fighters[i].grab.hold.active = false;
                self.fighters[i].grab.attached = false;
            }
        }

        // 4. `MobGrab::MoveTogether` (`MobGrab.cpp:323`).
        for attacker_idx in 0..n {
            if self.fighters[attacker_idx].state.id != MobStateId::LockSkill {
                continue;
            }
            let hold = self.fighters[attacker_idx].grab.hold;
            if !hold.active {
                continue;
            }
            let Some(victim_idx) = self.fighters[attacker_idx].grab.victim_idx else {
                continue;
            };
            if victim_idx >= n
                || victim_idx == attacker_idx
                || self.fighters[victim_idx].state.id != MobStateId::LockSkillDamage
            {
                continue;
            }

            // Mirror hold onto victim (`SetHoldInline`, `MobGrab.cpp:334`).
            self.fighters[victim_idx].grab.set_hold(
                hold.attacker_bone,
                hold.victim_bone,
                hold.offset,
                hold.flags,
            );
            if hold.flags & hold_flags::KEEP_PITCH == 0 {
                self.fighters[victim_idx].pitch = 0.0;
                self.fighters[victim_idx].pitch_to = 0.0;
            }

            let mut own_leads = hold.flags & hold_flags::VICTIM_LEADS == 0;
            let mut blends = hold.flags & hold_flags::NO_BLEND == 0;
            let (own, other) = (&self.fighters[attacker_idx], &self.fighters[victim_idx]);
            if hold.flags & (hold_flags::BY_REACH | hold_flags::BY_REACH_SMOOTH) != 0 {
                own_leads = own.reach >= other.reach;
                blends &= hold.flags & hold_flags::BY_REACH == 0;
            } else if hold.flags & (hold_flags::BY_HEIGHT | hold_flags::BY_HEIGHT_SMOOTH) != 0 {
                own_leads = own.view_height >= other.view_height;
                blends &= hold.flags & hold_flags::BY_HEIGHT == 0;
            }
            if self.fighters[attacker_idx].grab.by_wall {
                own_leads = false;
            }

            let (leader_idx, moved_idx, leader_bone, moved_bone) = if own_leads {
                (
                    attacker_idx,
                    victim_idx,
                    hold.attacker_bone,
                    hold.victim_bone,
                )
            } else {
                (
                    victim_idx,
                    attacker_idx,
                    hold.victim_bone,
                    hold.attacker_bone,
                )
            };

            let (leader_bone_world, leader_bone_axes) =
                self.fighters[leader_idx].slot_world(leader_bone);
            let (moved_bone_world, _) = self.fighters[moved_idx].slot_world(moved_bone);
            let moved_old_pos = self.fighters[moved_idx].position;
            let basis = if hold.flags & hold_flags::TURN_BY_MOTION != 0 {
                self.fighters[leader_idx].orientation()
            } else {
                leader_bone_axes
            };
            let mut target_pos =
                leader_bone_world + (moved_old_pos - moved_bone_world) + basis * hold.offset;

            if blends {
                let moved_in_air = self.fighters[moved_idx].in_air();
                let g = &mut self.fighters[attacker_idx].grab;
                if g.blend == 0.0 {
                    g.blend_from = moved_old_pos;
                }
                if moved_in_air {
                    g.blend = 1.0;
                }
                let rate = g.blend;
                target_pos = g.blend_from.lerp(target_pos, rate);
                g.blend = (g.blend + FIXED_DT * 8.0).clamp(0.0, 1.0);
            }

            // `kStopAtWall` (`MobGrab.cpp:441`): reject the move completely if a
            // wall sits between the old and target positions. Even without
            // `kStopAtWall`, always sweep through `terrain.move_body` so a grab
            // swing next to an invisible or solid wall can never teleport the
            // attached fighter through the boundary out of bounds.
            let blocked_by_wall = hold.flags & hold_flags::STOP_AT_WALL != 0
                && terrain
                    .cast_sphere(moved_old_pos + Vec3::Y * 0.1, target_pos, 0.2)
                    .is_some();
            if !blocked_by_wall {
                let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
                let (pos, horiz_push) = {
                    let moved = &mut self.fighters[moved_idx];
                    let constrained = terrain.move_body(
                        moved_old_pos - to_feet,
                        target_pos - to_feet,
                        moved.body,
                        true,
                    );
                    moved.floor = constrained.floor;
                    moved.no_footing = constrained.no_footing;
                    let mut pos = constrained.feet + to_feet;
                    if pos.y > self.ceiling {
                        pos.y = self.ceiling;
                    }
                    let flat = Vec3::new(pos.x, 0.0, pos.z);
                    let dist = flat.length();
                    if dist > self.arena_radius {
                        let pulled = flat * (self.arena_radius / dist);
                        pos.x = pulled.x;
                        pos.z = pulled.z;
                    }
                    moved.position = pos;
                    moved.velocity = Vec3::ZERO;
                    moved.grab.attached = true;
                    (
                        pos,
                        Vec3::new(pos.x - target_pos.x, 0.0, pos.z - target_pos.z),
                    )
                };
                // When a wall blocks the swung fighter, shift the leader away
                // from the wall by the same horizontal amount so both stay
                // aligned and strictly inside the arena.
                if horiz_push.length_squared() > 1e-4 {
                    let leader = &mut self.fighters[leader_idx];
                    let from = leader.position - to_feet;
                    let to = from + horiz_push;
                    let constrained = terrain.move_body(from, to, leader.body, leader.in_air());
                    leader.floor = constrained.floor;
                    leader.no_footing = constrained.no_footing;
                    let mut lpos = constrained.feet + to_feet;
                    if lpos.y > self.ceiling {
                        lpos.y = self.ceiling;
                    }
                    let flat = Vec3::new(lpos.x, 0.0, lpos.z);
                    let dist = flat.length();
                    if dist > self.arena_radius {
                        let pulled = flat * (self.arena_radius / dist);
                        lpos.x = pulled.x;
                        lpos.z = pulled.z;
                    }
                    leader.position = lpos;
                }
                let _ = pos;
            }
        }

        // 5. Sync `partner_landed` and `partner_alive` for next tick's
        // `MobShareStateLockSkill*` update.
        let states: Vec<(MobStateId, bool, f32)> = self
            .fighters
            .iter()
            .map(|f| (f.state.id, f.on_ground(), f.damage.ground_bounce_lock))
            .collect();
        for (i, &(state, _, _)) in states.iter().enumerate() {
            if state == MobStateId::LockSkill
                && let Some(v) = self.fighters[i].grab.victim_idx
                && v < n
            {
                let (vs, vg, vlock) = states[v];
                self.fighters[i].grab.partner_alive = vs != MobStateId::Dead;
                self.fighters[i].grab.partner_landed =
                    vs == MobStateId::LockSkillDamage && vg && vlock <= 0.0;
            } else if state == MobStateId::LockSkillDamage
                && let Some(a) = self.fighters[i].grab.attacker_idx
                && a < n
            {
                let (as_, ag, alock) = states[a];
                self.fighters[i].grab.partner_alive = as_ != MobStateId::Dead;
                self.fighters[i].grab.partner_landed =
                    as_ == MobStateId::LockSkill && ag && alock <= 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{BcmSet, FlickAssist};
    use crate::hit::item_flags;
    use crate::input::{PlayerInput, buttons};
    use crate::mob_action::{BacSet, slot};
    use crate::pad::PadLayout;
    use crate::pose::Rig;
    use crate::rollback::SyncTest;
    use toki_formats::bac::{
        BacAnimation, BacEntry, BacFile, BacFunction, BacHitbox, BacItemHeader, BacMovement,
        BacTargetColFlags, BacThrowHandler, BacTypeItems,
    };
    use toki_formats::bcm::{BcmEntry, BcmFile, BcmHoldType};
    use toki_formats::bdm::{BdmFile, state_index};
    use toki_formats::esk::{Bone, BoneTransform, Esk};

    fn hdr(start: i16, duration: i16) -> BacItemHeader {
        BacItemHeader {
            start_time: start,
            duration,
            unk04: 0,
            cond_flags: 0,
        }
    }

    fn anim(len: i16) -> BacTypeItems {
        BacTypeItems::Animation(vec![BacAnimation {
            hdr: hdr(0, len),
            ean_type: 5,
            ean_index: 0,
            flags: 0,
            frame_start: 0,
            frame_end: len,
            frame_loop: -1,
            unk16: 0,
            speed: 1.0,
            blend_weight: 0.0,
            blend_time: 0.0,
        }])
    }

    fn anim_loop(len: i16, loop_frame: i16) -> BacTypeItems {
        BacTypeItems::Animation(vec![BacAnimation {
            hdr: hdr(0, 1),
            ean_type: 5,
            ean_index: 0,
            flags: 0x20,
            frame_start: 0,
            frame_end: len,
            frame_loop: loop_frame,
            unk16: 0,
            speed: 1.0,
            blend_weight: 0.0,
            blend_time: 0.0,
        }])
    }

    fn test_rig(hand_pos: [f32; 3], foot_pos: [f32; 3]) -> Rig {
        let bone = |name: &str, parent: Option<usize>, pos: [f32; 3]| Bone {
            name: name.to_owned(),
            parent,
            child: None,
            sibling: None,
            relative: BoneTransform {
                position: [pos[0], pos[1], pos[2], 1.0],
                ..Default::default()
            },
            inv_bind: None,
        };
        Rig::from_esk(&Esk {
            bones: vec![
                bone("b_C_Base", None, [0.0, 0.0, 0.0]),
                bone("g_L_Hand", Some(0), hand_pos),
                bone("g_L_Foot", Some(0), foot_pos),
            ],
            ..Default::default()
        })
    }

    fn grab_bdm() -> BdmFile {
        // Build a synthetic v0 BDM with entry 164 (grab) and entry 71 (strike).
        const SUB_SIZE: usize = 0x80;
        const ENTRY_SIZE: usize = 4 + 10 * SUB_SIZE;
        let ids = [164i32, 71];
        let mut b = vec![0u8; 0x10 + ids.len() * ENTRY_SIZE];
        b[0..4].copy_from_slice(b"#BDM");
        b[4..6].copy_from_slice(&0xFFFEu16.to_le_bytes());
        b[8..12].copy_from_slice(&(ids.len() as u32).to_le_bytes());
        b[12..16].copy_from_slice(&0x10u32.to_le_bytes());

        for (ei, &id) in ids.iter().enumerate() {
            let base = 0x10 + ei * ENTRY_SIZE;
            b[base..base + 4].copy_from_slice(&id.to_le_bytes());
            for k in 0..10 {
                let off = base + 4 + k * SUB_SIZE;
                let dt = if id == 164 {
                    if matches!(
                        k,
                        state_index::KNOCKED_AWAY
                            | state_index::BOUND
                            | state_index::KNOCKED_AWAY_TYPE_6
                    ) {
                        damage_type::NONE
                    } else {
                        damage_type::GRAB
                    }
                } else {
                    damage_type::NORMAL
                };
                b[off..off + 2].copy_from_slice(&dt.to_le_bytes());
                if id == 71 {
                    b[off + 4..off + 6].copy_from_slice(&25u16.to_le_bytes());
                }
            }
        }
        BdmFile::parse(&b).expect("synthetic BDM parses")
    }

    fn grab_bcm() -> Arc<BcmSet> {
        let root = BcmEntry {
            index: 0,
            unk00: 0,
            dir_condition: 0,
            button_mask: 0,
            hold_type: BcmHoldType::PressEdge,
            loop_mode: 0,
            activator_state: 0,
            target_build: 0,
            level: 0,
            hold_frames: 0,
            max_loop_frames: 0,
            cancel_flags: 0,
            bac_entry_id_1c: 0,
            bac_id: -1,
            aux_22: [0, 0, 0, 0, u16::MAX, u16::MAX, 0],
            sibling: None,
            child: Some(1),
            loop_node: None,
            aux_3c: [0; 4],
            receiver_type: 0,
            unk50: 0,
            mob_cond: 0,
            stamina_cost: 0,
            ki_limit: 0,
            health_rate_bits: 0,
            form_stage: 0,
            form: -1,
            extra_flags: 0,
            model: 0,
        };
        let grab_entry = BcmEntry {
            index: 1,
            unk00: 0,
            dir_condition: 0,
            button_mask: buttons::GUARD | buttons::KIBLAST,
            hold_type: BcmHoldType::PressEdge,
            loop_mode: 0,
            activator_state: 0,
            target_build: 0,
            level: 0,
            hold_frames: 0,
            max_loop_frames: 0,
            cancel_flags: 0,
            bac_entry_id_1c: 0x1, // idle / neutral
            bac_id: 600,
            aux_22: [0, 0, 601, 602, u16::MAX, u16::MAX, 0],
            sibling: None,
            child: None,
            loop_node: None,
            aux_3c: [0; 4],
            receiver_type: 5,
            unk50: 0,
            mob_cond: 0,
            stamina_cost: 0,
            ki_limit: 0,
            health_rate_bits: 0,
            form_stage: 0,
            form: -1,
            extra_flags: 0,
            model: 0,
        };

        Arc::new(BcmSet::with_base(BcmFile {
            unk04: 0,
            entries_offset: 0x10,
            entries: vec![root, grab_entry],
        }))
    }

    /// Function 0x0b, 60 frames.
    const LOCK_60: (u16, [f32; 5]) = (0x0b, [60.0, 0.0, 0.0, 0.0, 0.0]);

    fn grab_bac(hand_pos: [f32; 3], foot_pos: [f32; 3], lock: (u16, [f32; 5])) -> Arc<BacSet> {
        let mut entries: Vec<BacEntry> = (0..610)
            .map(|index| BacEntry {
                index,
                flags: 0,
                unk06: 0,
                types: Vec::new(),
            })
            .collect();
        // Share actions: idle (0, 1), guard (0x36..0x3b), down (0x51..0x54), recovery (0x55..0x5c)
        for &id in &[
            0usize, 1, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x51, 0x52, 0x53, 0x54, 0x55, 0x5a,
            0x5b, 0x5c, 0x10a,
        ] {
            entries[id].types = vec![anim(20)];
        }

        // 600: grab starter with hitbox frames 2..8
        entries[600].types = vec![
            anim(20),
            BacTypeItems::Hitbox(vec![BacHitbox {
                hdr: hdr(2, 6),
                bdm_entry_id: 164,
                hitbox_flags: 0,
                damage_max: 0,
                unk0e: 0,
                unk10: 0,
                shape_flags: 0,
                bdm_bank: 0,
                unk14: 0,
                bone_index: 0,
                params: [0.0, 0.75, -0.8, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            }]),
        ];

        // 601: attacker LockSkill (holds victim bone 19 to attacker bone 20 for frames 0..14)
        entries[601].types = vec![
            anim(25),
            BacTypeItems::ThrowHandler(vec![BacThrowHandler {
                hdr: hdr(0, 14),
                flags: hold_flags::BIND_0 | hold_flags::NO_BLEND | step_flags::END_ACTION,
                bone_user: 20,   // g_L_Hand
                bone_victim: 19, // g_L_Foot
                bac_entry_id: -1,
                end_state: end_state::FW,
                pos: [0.0; 3],
            }]),
        ];

        // 602: victim LockSkillDamage part 1 (damage 80 at frame 10, chains to 603 at frame 15)
        entries[602].types = vec![
            anim(15),
            BacTypeItems::TargetColFlags(vec![BacTargetColFlags {
                hdr: hdr(0, 15),
                flags: 1, // HOLD (air_lock)
            }]),
            BacTypeItems::Function(vec![BacFunction {
                hdr: hdr(10, 2),
                func_type: 0x02,
                unk0a: 0,
                params: [80.0, 0.0, 0.0, 0.0, 0.0],
            }]),
            BacTypeItems::ThrowHandler(vec![BacThrowHandler {
                hdr: hdr(0, 15),
                flags: step_flags::END_ACTION | step_flags::READY1,
                bone_user: 0,
                bone_victim: 0,
                bac_entry_id: 603,
                end_state: end_state::FW,
                pos: [0.0; 3],
            }]),
        ];

        // 603: victim throw arc (loops 0..10 until landing -> 604; sets ukemi stun)
        entries[603].types = vec![
            anim_loop(10, 2),
            BacTypeItems::Movement(vec![BacMovement {
                hdr: hdr(0, 100),
                flags: 1,
                vel: [0.0, 0.14, -0.35],
                accel: [0.0, -0.015, 0.0],
            }]),
            BacTypeItems::Function(vec![BacFunction {
                hdr: hdr(0, 1),
                func_type: lock.0,
                unk0a: 0,
                params: lock.1,
            }]),
            BacTypeItems::ThrowHandler(vec![BacThrowHandler {
                hdr: hdr(0, 100),
                flags: step_flags::END_LANDED,
                bone_user: 0,
                bone_victim: 0,
                bac_entry_id: 604,
                end_state: end_state::BOUND,
                pos: [0.0; 3],
            }]),
        ];

        // 604: ground skid -> Down (posture 2)
        entries[604].types = vec![
            anim(10),
            BacTypeItems::ThrowHandler(vec![BacThrowHandler {
                hdr: hdr(0, 10),
                flags: step_flags::END_ACTION | step_flags::READY2,
                bone_user: 0,
                bone_victim: 0,
                bac_entry_id: -1,
                end_state: end_state::DOWN,
                pos: [0.0; 3],
            }]),
        ];

        let mut set = BacSet::with_chara(BacFile {
            header_floats: [0.0; 12],
            entries,
        });
        set.cmn_bdm = Some(grab_bdm());
        set.rig = Some(test_rig(hand_pos, foot_pos));
        Arc::new(set)
    }

    fn setup_grab_world(stun_frames: f32) -> BattleWorld {
        setup_grab_world_with((0x0b, [stun_frames, 0.0, 0.0, 0.0, 0.0]))
    }

    /// `lock` is the function (type, parameters) that locks the thrown one.
    fn setup_grab_world_with(lock: (u16, [f32; 5])) -> BattleWorld {
        let mut w = BattleWorld::new_training_arena();
        let bcm = grab_bcm();
        let bac_a = grab_bac([0.0, 1.5, -0.6], [0.0, 0.1, 0.0], lock);
        let bac_b = grab_bac([0.0, 1.5, -0.6], [0.0, 0.2, 0.0], lock);
        for (i, bac) in [(0usize, bac_a), (1, bac_b)] {
            w.fighters[i].set_bcm(Arc::clone(&bcm));
            w.fighters[i].set_bac(bac);
            w.fighters[i].set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        }
        w.fighters[0].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0);
        w.fighters[0].facing = Vec3::NEG_Z;
        w.fighters[1].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, -1.1);
        w.fighters[1].facing = Vec3::Z;
        w
    }

    #[test]
    fn commands_after_a_special_just_guard_do_not_start_by_themselves() {
        let starts = |extra_flags: u8| {
            let mut w = setup_grab_world(60.0);
            let mut file = grab_bcm().base.clone().unwrap();
            let entry = &mut file.entries[1];
            entry.button_mask = 0;
            entry.receiver_type = 1;
            entry.extra_flags = extra_flags;
            w.fighters[0].set_bcm(Arc::new(BcmSet::with_base(file)));
            (0..5).any(|_| {
                w.step(&[PlayerInput::default(); 2]);
                w.fighters[0].mob_action.action_id() == 600
            })
        };
        assert!(starts(0));
        assert!(!starts(0x10) && !starts(0x20) && !starts(0x30));
    }

    #[test]
    fn a_command_for_giants_leaves_others_to_the_next_one() {
        let played = |build: u8| {
            let mut w = setup_grab_world(60.0);
            w.fighters[1].build = build;
            let mut file = grab_bcm().base.clone().unwrap();
            let usual = file.entries[1];
            file.entries[1] = BcmEntry {
                target_build: 8,
                bac_id: 603,
                sibling: Some(2),
                ..usual
            };
            file.entries.push(BcmEntry { index: 2, ..usual });
            w.fighters[0].set_bcm(Arc::new(BcmSet::with_base(file)));
            let press = PlayerInput {
                buttons: buttons::GUARD | buttons::KIBLAST,
                ..PlayerInput::default()
            };
            (0..5).find_map(|_| {
                w.step(&[press, PlayerInput::default()]);
                let action = w.fighters[0].mob_action.action_id();
                (action >= 600).then_some(action)
            })
        };
        assert_eq!(played(4), Some(600));
        assert_eq!(played(8), Some(603));
    }

    #[test]
    fn negative_grab_damage_hurts_but_does_not_knock_out() {
        let hit = |health: f32, amount: f32, no_combo: bool| {
            let mut w = setup_grab_world(60.0);
            let terrain = Terrain::flat(0.0);
            let f = &mut w.fighters[1];
            f.health = health;
            f.grab.attacker_idx = Some(0);
            f.grab.pending_damage = Some(PendingGrabDamage {
                amount,
                no_combo,
                kind: 0,
            });
            w.update_grabs(&terrain);
            let f = &w.fighters[1];
            (f.health, f.stats.ko, f.stats.combo_count)
        };
        // Dragon Fist: -20 for every hit but the last, which is 140.
        assert_eq!(hit(500.0, -20.0, false), (480.0, false, 1));
        assert_eq!(hit(500.0, -20.0, true), (480.0, false, 0));
        assert_eq!(hit(10.0, -20.0, false), (0.1, false, 1));
        assert_eq!(hit(10.0, 140.0, false), (0.0, true, 1));
    }

    #[test]
    fn grab_beats_guard_attaches_applies_damage_chains_steps_and_restores_collision() {
        let mut w = setup_grab_world(60.0);
        let hp_before = w.fighters[1].health;

        let mut entered_lock = false;
        let mut bone_aligned = false;
        let mut saw_603 = false;
        let mut saw_604 = false;
        let mut entered_down = false;
        let mut combo = 0;

        for tick in 0..120 {
            let mut in0 = PlayerInput::default();
            let mut in1 = PlayerInput::default();
            if tick == 2 {
                in0.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            if tick < 10 {
                in1.buttons = buttons::GUARD;
            }
            w.step(&[in0, in1]);

            if w.fighters[0].state.id == MobStateId::LockSkill
                && w.fighters[1].state.id == MobStateId::LockSkillDamage
            {
                entered_lock = true;
                assert!(!w.fighters[0].chara_collision);
                assert!(!w.fighters[1].chara_collision);
                assert!(w.fighters[1].mob_action.is_borrowing_bac());
                assert_eq!(w.fighters[1].grab_anim_owner(), Some(w.fighters[0].id));
                if w.fighters[0].grab.hold.active {
                    let (hand, _) = w.fighters[0].slot_world(20);
                    let (foot, _) = w.fighters[1].slot_world(19);
                    if hand.distance(foot) < 0.05 {
                        bone_aligned = true;
                    }
                }
            }
            if w.fighters[1].state.id == MobStateId::LockSkillDamage {
                match w.fighters[1].mob_action.action_id() {
                    603 => saw_603 = true,
                    604 => saw_604 = true,
                    _ => {}
                }
            }
            combo = combo.max(w.fighters[1].stats.combo_count);
            if w.fighters[1].state.id == MobStateId::Down {
                entered_down = true;
                assert_eq!(w.fighters[1].damage.posture, 2);
                assert!(w.fighters[1].chara_collision);
                assert!(!w.fighters[1].mob_action.is_borrowing_bac());
                assert_eq!(w.fighters[1].grab_anim_owner(), None);
            }
        }

        assert!(entered_lock, "grab should beat Guard and enter LockSkill");
        assert!(
            bone_aligned,
            "victim bone 19 should align to attacker bone 20"
        );
        assert!(saw_603, "victim should chain 602 -> 603");
        assert!(saw_604, "victim should chain 603 -> 604 on landing");
        assert!(entered_down, "victim should finish 604 into Down");
        assert!((hp_before - w.fighters[1].health - 80.0).abs() < 1e-3);
        assert_eq!(combo, 1, "the throw's damage counts as a hit");
        assert!(w.fighters[0].chara_collision);
        assert!(w.fighters[1].chara_collision);
    }

    /// Bardock's Revenge Assault goes on with more blows after its throw.
    #[test]
    fn a_skill_goes_on_after_its_throw() {
        let mut w = setup_grab_world(60.0);
        let mut file = grab_bcm().base.clone().unwrap();
        file.entries[1].child = Some(2);
        let mut next = file.entries[1];
        next.index = 2;
        next.button_mask = 0;
        next.bac_entry_id_1c = 0;
        next.bac_id = 605;
        next.aux_22 = [0, 0, 0, 0, u16::MAX, u16::MAX, 0];
        next.child = None;
        next.receiver_type = 3;
        file.entries.push(next);
        w.fighters[0].set_bcm(Arc::new(BcmSet::with_base(file)));

        let mut bac = grab_bac([0.0, 1.5, -0.6], [0.0, 0.1, 0.0], LOCK_60);
        let set = Arc::get_mut(&mut bac).unwrap();
        let entries = &mut set.slots.iter_mut().flatten().next().unwrap().entries;
        entries[605].types = vec![anim(20)];
        entries[601].types.push(BacTypeItems::BcmCallback(vec![
            toki_formats::bac::BacBcmCallback {
                hdr: hdr(18, 4),
                cancel_flags: 0x404,
            },
        ]));
        w.fighters[0].set_bac(bac);

        let mut played = Vec::new();
        for tick in 0..60 {
            let mut input = PlayerInput::default();
            if tick == 2 {
                input.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            w.step(&[input]);
            let action = w.fighters[0].mob_action.action_id();
            if action >= 600 && played.last() != Some(&action) {
                played.push(action);
            }
        }
        assert_eq!(played, [600, 601, 605]);
    }

    #[test]
    fn both_face_the_same_way_even_if_they_were_turning() {
        let mut w = setup_grab_world(60.0);
        let grab = PlayerInput {
            buttons: buttons::GUARD | buttons::KIBLAST,
            ..Default::default()
        };
        for tick in 0..40 {
            // Whoever fights a moving opponent is always about to turn.
            w.fighters[0].turn = 0.3;
            w.fighters[1].turn = -0.8;
            w.step(&[if tick == 2 { grab } else { Default::default() }]);
            if w.fighters[1].state.id == MobStateId::LockSkillDamage {
                let [own, other] = [0, 1].map(|i| w.fighters[i].facing);
                assert!(own.distance(other) < 1e-6, "{own} {other}");
                return;
            }
        }
        panic!("the grab missed");
    }

    #[test]
    fn mutual_grab_on_same_tick_cancels_both() {
        let mut w = setup_grab_world(60.0);
        let hp0 = w.fighters[0].health;
        let hp1 = w.fighters[1].health;

        let mut p0_swung = false;
        let mut p1_swung = false;
        for tick in 0..40 {
            let mut input = PlayerInput::default();
            if tick == 2 {
                input.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            w.step(&[input, input]);
            if w.fighters[0].state.id == MobStateId::Skill
                && w.fighters[0].mob_action.action_id() == 600
            {
                p0_swung = true;
            }
            if w.fighters[1].state.id == MobStateId::Skill
                && w.fighters[1].mob_action.action_id() == 600
            {
                p1_swung = true;
            }
            assert!(!w.fighters[0].state.id.is_lock_skill());
            assert!(!w.fighters[1].state.id.is_lock_skill());
        }
        assert!(
            p0_swung && p1_swung,
            "both fighters should execute grab starter 600"
        );
        assert_eq!(w.fighters[0].health, hp0);
        assert_eq!(w.fighters[1].health, hp1);
    }

    #[test]
    fn grab_whiffs_against_invincible_and_knocked_away_victims() {
        // Invincible victim
        let mut w = setup_grab_world(60.0);
        w.fighters[1].damage.set_invincible(30.0);
        for tick in 0..20 {
            let mut in0 = PlayerInput::default();
            if tick == 2 {
                in0.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            w.step(&[in0, PlayerInput::default()]);
            assert!(!w.fighters[0].state.id.is_lock_skill());
            assert!(!w.fighters[1].state.id.is_lock_skill());
        }

        // Knocked-away victim (BlowDown -> BDM state_index::KNOCKED_AWAY == NONE)
        let mut w2 = setup_grab_world(60.0);
        w2.fighters[1].state.id = MobStateId::BlowDown;
        w2.fighters[1].airborne = true;
        w2.fighters[1].position.y = FIGHTER_HALF_HEIGHT + 0.3;
        for tick in 0..12 {
            let mut in0 = PlayerInput::default();
            if tick == 2 {
                in0.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            w2.step(&[in0, PlayerInput::default()]);
            assert!(!w2.fighters[0].state.id.is_lock_skill());
            assert!(!w2.fighters[1].state.id.is_lock_skill());
        }
    }

    #[test]
    fn ultra_instinct_dodges_throws_until_the_stamina_breaks() {
        use crate::mob_action::functions;
        use toki_formats::bac::{BacFunction, BacTypeItems};
        for is_broken in [false, true] {
            let mut w = setup_grab_world(60.0);
            let mut bac = (*grab_bac([0.0, 1.5, -0.6], [0.0, 0.2, 0.0], LOCK_60)).clone();
            for entry in bac.slots.iter_mut().flatten().flat_map(|b| &mut b.entries) {
                entry.types.push(BacTypeItems::Function(vec![BacFunction {
                    hdr: hdr(0, 1000),
                    func_type: functions::DODGE,
                    unk0a: 0,
                    params: [100.0, 0.0, 0.0, 0.0, 0.0],
                }]));
            }
            let f = &mut w.fighters[1];
            f.set_bac(Arc::new(bac));
            if is_broken {
                f.stats
                    .start_stamina_break(-1.0, &mut f.stamina, f.max_stamina);
            }
            let (mut grabbed, mut dodged) = (false, false);
            for tick in 0..20 {
                let mut in0 = PlayerInput::default();
                if tick == 2 {
                    in0.buttons = buttons::GUARD | buttons::KIBLAST;
                }
                w.step(&[in0, PlayerInput::default()]);
                grabbed |= w.fighters[1].state.id.is_lock_skill();
                dodged |= w.fighters[1].state.id == MobStateId::SwayGks;
            }
            assert_eq!((grabbed, dodged), (is_broken, !is_broken));
        }
    }

    #[test]
    fn a_counter_cannot_be_grabbed_but_catches_the_grab() {
        use toki_formats::bac::{BacInvulnerability, BacItemHeader, BacTypeItems};
        // Kind 2 is armour against blows alone.
        for (kind, holds) in [(2, false), (3, true), (6, true), (7, true)] {
            let mut w = setup_grab_world(60.0);
            let mut bac = (*grab_bac([0.0, 1.5, -0.6], [0.0, 0.2, 0.0], LOCK_60)).clone();
            let own = bac.slots[slot::CHARA].as_mut().unwrap();
            own.entries[10].types = vec![
                anim(40),
                BacTypeItems::Invulnerability(vec![BacInvulnerability {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 40,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    invuln_type: kind,
                    invuln_flags: 0,
                }]),
            ];
            w.fighters[1].set_bac(Arc::new(bac));
            w.fighters[1].enter_skill(10, &Default::default());
            let mut grabbed = false;
            let mut caught = false;
            for tick in 0..20 {
                let mut in0 = PlayerInput::default();
                if tick == 2 {
                    in0.buttons = buttons::GUARD | buttons::KIBLAST;
                }
                w.step(&[in0, PlayerInput::default()]);
                grabbed |= w.fighters[1].state.id.is_lock_skill();
                caught |= w.fighters[1].damage.blow_caught;
            }
            assert_eq!(grabbed, !holds, "{kind}");
            assert_eq!(caught, kind >= 6, "{kind}");
        }
    }

    #[test]
    fn grabbed_flag_hitbox_fires_only_during_lock_skill() {
        let mut bac = (*grab_bac([0.0, 1.5, -0.6], [0.0, 0.1, 0.0], LOCK_60)).clone();
        // Add a GRABBED-flagged strike hitbox to action 605 (normal Skill) and 601 (LockSkill).
        let grabbed_hb = BacHitbox {
            hdr: hdr(1, 5),
            bdm_entry_id: 71,
            hitbox_flags: item_flags::GRABBED,
            damage_max: 0,
            unk0e: 0,
            unk10: 0,
            shape_flags: 0,
            bdm_bank: 0,
            unk14: 0,
            bone_index: 0,
            params: [0.0, 0.75, -0.8, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let chara = bac.slots[slot::CHARA].as_mut().unwrap();
        chara.entries[605].types = vec![anim(10), BacTypeItems::Hitbox(vec![grabbed_hb])];
        chara.entries[601]
            .types
            .push(BacTypeItems::Hitbox(vec![grabbed_hb]));
        let bac = Arc::new(bac);

        // Outside LockSkill (in Skill): GRABBED hitbox must not fire.
        let mut w = BattleWorld::new_training_arena();
        w.fighters[0].set_bac(Arc::clone(&bac));
        w.fighters[1].set_bac(Arc::clone(&bac));
        w.fighters[0].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0);
        w.fighters[0].facing = Vec3::NEG_Z;
        w.fighters[1].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, -1.0);
        w.fighters[1].facing = Vec3::Z;
        w.fighters[0].state.id = MobStateId::Skill;
        w.fighters[0].mob_action.start_action(605);
        for _ in 0..4 {
            w.step(&[PlayerInput::default(), PlayerInput::default()]);
            assert!(w.hits.is_empty(), "GRABBED hitbox should not fire in Skill");
        }

        // Inside LockSkill: GRABBED hitbox fires.
        w.fighters[0].state.id = MobStateId::LockSkill;
        w.fighters[0].grab.partner_alive = true;
        w.fighters[0].mob_action.start_action(601);
        let mut hit_seen = false;
        for _ in 0..4 {
            w.step(&[PlayerInput::default(), PlayerInput::default()]);
            if !w.hits.is_empty() {
                hit_seen = true;
                break;
            }
        }
        assert!(hit_seen, "GRABBED hitbox should fire during LockSkill");
    }

    /// How many ticks into 603 someone who keeps pressing `button` gets out,
    /// and into which state. An evasive skill (action 12) is on heavy.
    fn gets_out(lock: (u16, [f32; 5]), button: u32) -> Option<(usize, MobStateId)> {
        let mut w = setup_grab_world_with(lock);
        let mut file = grab_bcm().base.clone().unwrap();
        let mut evasive = file.entries[1];
        evasive.index = 2;
        evasive.button_mask = buttons::HEAVY;
        evasive.bac_entry_id_1c = 0x10;
        evasive.bac_id = 0x10a;
        evasive.receiver_type = 5;
        file.entries[1].sibling = Some(2);
        file.entries.push(evasive);
        w.fighters[1].set_bcm(Arc::new(BcmSet::with_base(file)));
        for f in &mut w.fighters {
            f.position.y = FIGHTER_HALF_HEIGHT + 30.0;
            f.airborne = true;
        }
        let mut entered = None;
        for tick in 0..120 {
            let mut inputs = [PlayerInput::default(); 2];
            if tick == 2 {
                inputs[0].buttons = buttons::GUARD | buttons::KIBLAST;
            }
            if entered.is_some() && tick % 2 == 0 {
                inputs[1].buttons = button;
            }
            w.step(&inputs);
            let f = &w.fighters[1];
            if f.state.id == MobStateId::LockSkillDamage {
                if entered.is_none() && f.mob_action.action_id() == 603 {
                    entered = Some(tick);
                }
            } else if let Some(entered) = entered {
                return Some((tick - entered, f.state.id));
            }
        }
        None
    }

    #[test]
    fn throws_set_how_long_the_held_one_cannot_recover() {
        // Function 0x0b, and 0x50 and 0x54, which Steel Mirage and Raid Blast use.
        for function in [0x0b, 0x50, 0x54] {
            for frames in [10.0, 40.0] {
                let lock = (function, [frames, 0.0, 0.0, 0.0, 0.0]);
                let (ticks, state) = gets_out(lock, buttons::ASCEND).unwrap();
                assert_eq!(state, MobStateId::DownRecovery, "{function:#x}");
                let late = ticks as f32 - frames;
                assert!((0.0..=3.0).contains(&late), "{function:#x}: {ticks}");
            }
        }
    }

    #[test]
    fn evasive_skills_end_a_throw_only_where_it_allows_them() {
        // Locked against recoveries for longer than the test runs.
        let lock = |function, evasive| {
            let lock = (function, [200.0, 200.0, evasive, 0.0, 0.0]);
            // Otherwise the throw ends on the ground.
            gets_out(lock, buttons::HEAVY).filter(|(_, state)| *state == MobStateId::Skill)
        };
        let (ticks, _) = lock(0x50, 30.0).unwrap();
        assert!((30..=33).contains(&ticks), "{ticks}");
        assert_eq!(lock(0x50, 0.0), None);
        assert_eq!(lock(0x0b, 30.0), None);
    }

    #[test]
    fn grab_victim_can_ukemi_after_stun_lock_expires() {
        // High air grab so 603 stays airborne long enough for stun_frames (8) to expire.
        let mut w = setup_grab_world(8.0);
        w.fighters[0].position.y = FIGHTER_HALF_HEIGHT + 12.0;
        w.fighters[0].airborne = true;
        w.fighters[1].position.y = FIGHTER_HALF_HEIGHT + 12.0;
        w.fighters[1].airborne = true;

        let mut entered_603_tick = None;
        let mut recovered = false;
        for tick in 0..80 {
            let mut in0 = PlayerInput::default();
            let mut in1 = PlayerInput::default();
            if tick == 2 {
                in0.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            if let Some(t603) = entered_603_tick {
                if tick == t603 + 2 {
                    // Press too early (while recovery_lock > 0): must NOT ukemi yet.
                    in1.buttons = buttons::ASCEND;
                } else if tick == t603 + 12 {
                    // Press after 8-frame stun expires: must ukemi into DownRecovery.
                    in1.buttons = buttons::ASCEND;
                }
            }
            w.step(&[in0, in1]);
            if entered_603_tick.is_none()
                && w.fighters[1].state.id == MobStateId::LockSkillDamage
                && w.fighters[1].mob_action.action_id() == 603
            {
                entered_603_tick = Some(tick);
            }
            if let Some(t603) = entered_603_tick {
                if tick <= t603 + 5 {
                    assert_eq!(
                        w.fighters[1].state.id,
                        MobStateId::LockSkillDamage,
                        "ukemi must be locked until stun_frames expires"
                    );
                }
                if w.fighters[1].state.id == MobStateId::DownRecovery {
                    recovered = true;
                    break;
                }
            }
        }
        assert!(entered_603_tick.is_some());
        assert!(
            recovered,
            "victim should ukemi into DownRecovery once stun expires"
        );
    }

    #[test]
    fn sync_test_passes_during_active_grab() {
        let initial = setup_grab_world(60.0);
        let mut sync = SyncTest::new(initial, 8);
        for tick in 0..110 {
            let mut in0 = PlayerInput::default();
            if tick == 2 {
                in0.buttons = buttons::GUARD | buttons::KIBLAST;
            }
            if let Err(desync) = sync.advance(&[in0, PlayerInput::default()]) {
                panic!("rollback desync during active grab: {desync}");
            }
        }
        assert_eq!(sync.frame(), 110);
    }

    #[test]
    fn grab_against_invisible_wall_never_pushes_either_fighter_out_of_bounds() {
        use crate::stage_mesh::StageMesh;
        use crate::terrain::Terrain;

        // Enclosed box: floor at y=0, invisible walls at z = -4.0 and x = ±4.0.
        let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| [([a, b, c], false), ([a, c, d], false)];
        let mut tris = Vec::new();
        // Floor y = 0
        tris.extend(quad(
            Vec3::new(-10.0, 0.0, -10.0),
            Vec3::new(10.0, 0.0, -10.0),
            Vec3::new(10.0, 0.0, 10.0),
            Vec3::new(-10.0, 0.0, 10.0),
        ));
        // Invisible north wall at z = -4.0
        tris.extend(quad(
            Vec3::new(-10.0, 0.0, -4.0),
            Vec3::new(10.0, 0.0, -4.0),
            Vec3::new(10.0, 20.0, -4.0),
            Vec3::new(-10.0, 20.0, -4.0),
        ));
        let mesh = StageMesh::new_with_splat(tris).unwrap();

        // Hand reaches 2.5 m forward (-Z) — well past the z = -4.0 wall when
        // grabbing from z = -2.2.
        let bcm = grab_bcm();
        let bac_a = grab_bac([0.0, 1.5, -2.5], [0.0, 0.1, 0.0], LOCK_60);
        let bac_b = grab_bac([0.0, 1.5, -2.5], [0.0, 0.2, 0.0], LOCK_60);

        for (label, atk_z, vic_z) in [
            ("facing_wall_close_by_wall", -2.8f32, -3.3f32),
            ("facing_wall_mid_range", -2.1f32, -3.1f32),
        ] {
            let mut w = BattleWorld::new_training_arena();
            w.terrain = Arc::new(Terrain::Mesh(mesh.clone()));
            for (i, bac) in [(0usize, Arc::clone(&bac_a)), (1, Arc::clone(&bac_b))] {
                w.fighters[i].set_bcm(Arc::clone(&bcm));
                w.fighters[i].set_bac(bac);
                w.fighters[i]
                    .set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
            }
            w.fighters[0].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, atk_z);
            w.fighters[0].facing = Vec3::NEG_Z;
            w.fighters[1].position = Vec3::new(0.0, FIGHTER_HALF_HEIGHT, vic_z);
            w.fighters[1].facing = Vec3::Z;

            let mut grabbed = false;
            for tick in 0..120 {
                let mut in0 = PlayerInput::default();
                if tick == 2 {
                    in0.buttons = buttons::GUARD | buttons::KIBLAST;
                }
                w.step(&[in0, PlayerInput::default()]);
                if w.fighters[1].state.id == MobStateId::LockSkillDamage {
                    grabbed = true;
                }
                for (fi, f) in w.fighters.iter().enumerate() {
                    assert!(
                        f.position.z > -4.0,
                        "{label} tick {tick}: fighter {fi} escaped invisible wall at z=-4.0 (z={})",
                        f.position.z
                    );
                }
            }
            assert!(grabbed, "{label}: grab should have connected");
        }
    }
}
