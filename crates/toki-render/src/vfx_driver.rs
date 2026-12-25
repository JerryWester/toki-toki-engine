//! Render-side battle VFX driver: watches [`toki_sim::BattleWorld`] outside the
//! deterministic simulation and triggers XV2 `.eepk` effects on [`VfxSystem`].
//!
//! Mirrors the read-only observation pattern of [`toki_sim::CameraSystem`] so
//! `BattleWorld` stays plain rollback-safe state.
//!
//! Triggers covered:
//! - **BAC Type `0x08` (`BacEffect`)**: step vanish, Z-vanish, burst dash bursts,
//!   boost trails (`BTL_CMN` 40/41), attack swings, stage footsteps/dust (`bank=1`).
//! - **Auras (`BacType13AuraEffect` + `MobStateId::BoostDash`)**: character aura
//!   start/loop/end via `aura_setting.aur` -> `BTL_AURA.eepk`.
//! - **Hit effects (`world.hits` + `world.resolved_hits`)**: `BdmSubEntry::effects()`
//!   (including HP-scaled `0x14`/`0x15` offsets), guard sparks, Just Guard, and
//!   stamina-break bursts.
//! - **Speed lines**: real `BTL_CMN` boost-dash trace ribbons plus velocity-aligned
//!   motion streaks during boost dash, burst dash, and high-speed flight.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3, Vec4};
use toki_formats::bac::{BacEffect, BacTypeItems};
use toki_formats::vfx::{AurFile, aura_slot};
use toki_sim::mob_action::{Trigger, item_trigger};
use toki_sim::mob_state::MobStateId;
use toki_sim::{BattleWorld, FIGHTER_HALF_HEIGHT, Fighter};

use crate::vfx::{BoneMatrixLookup, VfxPackageKey, VfxSpawnRequest, VfxSystem};

/// Default melee hit spark in `BTL_CMN.eepk` (`0x14` = 20) when a BDM entry has no
/// explicit VFX slot.
const FALLBACK_HIT_EFFECT: u32 = 20;
/// Guard block flash in `BTL_CMN.eepk`.
const GUARD_HIT_EFFECT: u32 = 25;
/// Just Guard burst in `BTL_CMN.eepk`.
const JUST_GUARD_EFFECT: u32 = 26;
/// Heavy stamina/guard break shockwave (`Mob.cpp` status `0x20` -> `0x32`).
const STAMINA_BREAK_EFFECT: u32 = 0x32;

/// Minimum fighter speed (m/frame) to emit high-speed flight/step speed lines.
const SPEED_LINE_THRESHOLD: f32 = 0.28;

#[derive(Debug, Default)]
struct WatchedFighter {
    starts: u32,
    last_frame: i32,
    prev_state: Option<MobStateId>,
    aura_id: u32,
    /// Currently looping aura `(slot_type, vfx_handle)` (e.g. `BoostLoop`).
    active_aura: Option<(u32, u64)>,
    /// True if the active aura was started automatically by `BoostDash` or Burst Dash
    /// rather than an explicit `BacAuraEffect`.
    auto_aura: bool,
    /// Active non-persistent effects spawned by the current BAC action.
    action_effects: Vec<u64>,
}

/// Watches battle state transitions and drives [`VfxSystem`].
#[derive(Debug, Default)]
pub struct VfxDriver {
    aur: Option<AurFile>,
    last_tick: u64,
    watched: HashMap<u32, WatchedFighter>,
}

impl VfxDriver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs parsed `data/system/aura_setting.aur`.
    pub fn set_aur(&mut self, aur: AurFile) {
        self.aur = Some(aur);
    }

    /// Sets the `aura_setting.aur` aura ID for `fighter_id`.
    pub fn set_fighter_aura_id(&mut self, fighter_id: u32, aura_id: u32) {
        self.watched.entry(fighter_id).or_default().aura_id = aura_id;
    }

    /// Resets transient watcher state (e.g. on stage change or match restart),
    /// preserving per-fighter `aura_id` mappings.
    pub fn reset(&mut self) {
        self.last_tick = 0;
        for w in self.watched.values_mut() {
            w.starts = 0;
            w.last_frame = -1;
            w.prev_state = None;
            w.active_aura = None;
            w.auto_aura = false;
            w.action_effects.clear();
        }
    }

    /// Observes one simulation tick and updates [`VfxSystem`] accordingly.
    pub fn update(
        &mut self,
        world: &BattleWorld,
        vfx: &mut VfxSystem,
        lookup: &dyn BoneMatrixLookup,
    ) {
        if world.tick == self.last_tick {
            return;
        }
        // Handle rollback or match restart cleanly without duplicating effects.
        if world.tick == 0 || world.tick < self.last_tick {
            self.last_tick = world.tick;
            for w in self.watched.values_mut() {
                w.last_frame = -1;
            }
            return;
        }
        let dt_ticks = (world.tick - self.last_tick).min(4) as f32;
        self.last_tick = world.tick;

        self.watch_fighters(world, vfx, lookup);
        self.watch_hits(world, vfx, lookup);
        self.emit_movement_speed_lines(world, vfx);

        vfx.step(dt_ticks, lookup);
    }

    fn watch_fighters(
        &mut self,
        world: &BattleWorld,
        vfx: &mut VfxSystem,
        lookup: &dyn BoneMatrixLookup,
    ) {
        for (fighter_idx, fighter) in world.fighters.iter().enumerate() {
            let fid = fighter.id;
            let state = fighter.state.id;
            let action = &fighter.mob_action;

            let (prev_state, prev_starts, prev_frame, aura_id) = {
                let w = self.watched.entry(fid).or_default();
                (w.prev_state, w.starts, w.last_frame, w.aura_id)
            };

            // 1. State-driven BoostDash aura transitions.
            if prev_state != Some(state) {
                if state == MobStateId::BoostDash {
                    self.play_aura_slot(
                        fid,
                        aura_id,
                        aura_slot::BOOST_START,
                        false,
                        fighter,
                        vfx,
                        lookup,
                    );
                    self.start_looping_aura(
                        fid,
                        aura_id,
                        aura_slot::BOOST_LOOP,
                        true,
                        fighter,
                        vfx,
                        lookup,
                    );
                } else if prev_state == Some(MobStateId::BoostDash) {
                    self.stop_auto_aura(fid, vfx);
                    self.play_aura_slot(
                        fid,
                        aura_id,
                        aura_slot::BOOST_END,
                        false,
                        fighter,
                        vfx,
                        lookup,
                    );
                }
                if let Some(w) = self.watched.get_mut(&fid) {
                    w.prev_state = Some(state);
                }
            }

            // 2. Action-driven BAC Type 0x08 (Effect) & Type 0x13 (AuraEffect).
            let is_new = prev_starts != action.starts();
            if !is_new && prev_frame == action.raw_frame() {
                continue;
            }

            if is_new && let Some(w) = self.watched.get_mut(&fid) {
                // Stop auto-flared burst-dash aura when the skill action ends.
                if w.auto_aura && state != MobStateId::BoostDash {
                    if let Some((_, handle)) = w.active_aura.take() {
                        vfx.stop(handle);
                    }
                    w.auto_aura = false;
                }
                w.action_effects.clear();
            }

            if let Some(w) = self.watched.get_mut(&fid) {
                w.starts = action.starts();
                w.last_frame = action.raw_frame();
            }

            let Some(entry) = action.entry() else {
                continue;
            };
            let from = if is_new { -1 } else { action.prev_frame() };
            let cur = action.raw_frame();
            let end = action.end_frame();

            // Detect homing burst dash actions so they flare the fighter's boost aura
            // even when the BAC entry doesn't emit a separate Type 0x13 item.
            if is_new
                && state == MobStateId::Skill
                && entry
                    .types
                    .iter()
                    .any(|t| matches!(t, BacTypeItems::HomingMovement(v) if !v.is_empty()))
            {
                let has_explicit_aura = !entry.aura_effects().is_empty();
                if !has_explicit_aura {
                    self.play_aura_slot(
                        fid,
                        aura_id,
                        aura_slot::BOOST_START,
                        false,
                        fighter,
                        vfx,
                        lookup,
                    );
                    self.start_looping_aura(
                        fid,
                        aura_id,
                        aura_slot::BOOST_LOOP,
                        true,
                        fighter,
                        vfx,
                        lookup,
                    );
                }
            }

            for item in entry.effects() {
                let trig = item_trigger(from, cur, &item.hdr, end);
                if matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                    self.handle_bac_effect(world, fighter_idx, fighter, item, vfx, lookup);
                }
            }

            for item in entry.aura_effects() {
                let trig = item_trigger(from, cur, &item.hdr, end);
                if matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                    let slot = item.aura_type as u32;
                    if (item.flags & 0x1) != 0 {
                        self.stop_active_aura(fid, vfx);
                    } else if slot == aura_slot::BOOST_LOOP
                        || slot == aura_slot::KIAI_CHARGE
                        || slot == aura_slot::KIRYOKU_MAX
                    {
                        self.start_looping_aura(fid, aura_id, slot, false, fighter, vfx, lookup);
                    } else {
                        self.play_aura_slot(fid, aura_id, slot, false, fighter, vfx, lookup);
                    }
                }
            }
        }
    }

    fn handle_bac_effect(
        &mut self,
        world: &BattleWorld,
        fighter_idx: usize,
        fighter: &Fighter,
        item: &BacEffect,
        vfx: &mut VfxSystem,
        lookup: &dyn BoneMatrixLookup,
    ) {
        if item.effect_id < 0 {
            return;
        }
        let effect_id = item.effect_id as u32;
        let package = match item.eepk_type {
            0 => {
                if item.skill_id > 0 {
                    VfxPackageKey::new(0, item.skill_id as u32)
                } else {
                    VfxPackageKey::BTL_CMN
                }
            }
            1 => VfxPackageKey::STAGE,
            2 => VfxPackageKey::new(2, fighter.id),
            bank => VfxPackageKey::new(bank, item.skill_id.max(0) as u32),
        };

        // Flag bit 0x1 stops an already-running effect matching (package, effect_id).
        if (item.flags & 0x1) != 0 {
            vfx.stop_matching(fighter.id, package, effect_id);
            return;
        }

        // Flag bit 0x4 targets the opponent / lock-on target instead of self.
        let target_fighter = if (item.flags & 0x4) != 0 {
            resolve_opponent(world, fighter_idx).unwrap_or(fighter)
        } else {
            fighter
        };

        let world_matrix = lookup
            .fighter_bone_by_slot(target_fighter.id, item.bone_link)
            .or_else(|| lookup.fighter_root_matrix(target_fighter.id))
            .unwrap_or_else(|| fighter_fallback_matrix(target_fighter));

        if let Some(handle) = vfx.play(VfxSpawnRequest {
            package,
            effect_id,
            owner_fighter: Some(target_fighter.id),
            bone_slot: Some(item.bone_link),
            world_matrix,
            offset_pos: Vec3::from(item.pos),
            offset_rot: Vec3::from(item.rot),
            scale: 1.0,
        }) && let Some(w) = self.watched.get_mut(&fighter.id)
        {
            w.action_effects.push(handle);
        }
    }

    fn resolve_aura_effect_id(&self, aura_id: u32, slot: u32) -> Option<u32> {
        if let Some(aur) = &self.aur
            && let Some(entry) = aur.aura(aura_id).or_else(|| aur.aura(0))
        {
            return entry.effect_id(slot);
        }
        // Fallback to Aura 0 standard slots in BTL_AURA.eepk (30..34).
        match slot {
            0..=4 => Some(30 + slot),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn play_aura_slot(
        &mut self,
        fid: u32,
        aura_id: u32,
        slot: u32,
        _auto: bool,
        fighter: &Fighter,
        vfx: &mut VfxSystem,
        lookup: &dyn BoneMatrixLookup,
    ) -> Option<u64> {
        let effect_id = self.resolve_aura_effect_id(aura_id, slot)?;
        let world_matrix = lookup
            .fighter_root_matrix(fid)
            .unwrap_or_else(|| fighter_fallback_matrix(fighter));
        vfx.play(VfxSpawnRequest {
            package: VfxPackageKey::BTL_AURA,
            effect_id,
            owner_fighter: Some(fid),
            bone_slot: Some(4), // b_C_Pelvis
            world_matrix,
            ..Default::default()
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn start_looping_aura(
        &mut self,
        fid: u32,
        aura_id: u32,
        slot: u32,
        auto: bool,
        fighter: &Fighter,
        vfx: &mut VfxSystem,
        lookup: &dyn BoneMatrixLookup,
    ) {
        if let Some(w) = self.watched.get(&fid)
            && let Some((cur_slot, _)) = w.active_aura
            && cur_slot == slot
        {
            return;
        }
        self.stop_active_aura(fid, vfx);
        if let Some(handle) = self.play_aura_slot(fid, aura_id, slot, auto, fighter, vfx, lookup) {
            let w = self.watched.entry(fid).or_default();
            w.active_aura = Some((slot, handle));
            w.auto_aura = auto;
        }
    }

    fn stop_active_aura(&mut self, fid: u32, vfx: &mut VfxSystem) {
        if let Some(w) = self.watched.get_mut(&fid) {
            if let Some((_, handle)) = w.active_aura.take() {
                vfx.stop(handle);
            }
            w.auto_aura = false;
        }
    }

    fn stop_auto_aura(&mut self, fid: u32, vfx: &mut VfxSystem) {
        if let Some(w) = self.watched.get_mut(&fid)
            && w.auto_aura
        {
            if let Some((_, handle)) = w.active_aura.take() {
                vfx.stop(handle);
            }
            w.auto_aura = false;
        }
    }

    fn watch_hits(
        &mut self,
        world: &BattleWorld,
        vfx: &mut VfxSystem,
        lookup: &dyn BoneMatrixLookup,
    ) {
        for resolved in &world.resolved_hits {
            if resolved.attacker == resolved.victim {
                continue;
            }
            let Some(victim) = world.fighters.get(resolved.victim) else {
                continue;
            };
            let hit = world
                .hits
                .iter()
                .find(|h| {
                    h.attacker == resolved.attacker
                        && h.victim == resolved.victim
                        && h.hit_id == resolved.hit_id
                })
                .or_else(|| {
                    world
                        .hits
                        .iter()
                        .find(|h| h.attacker == resolved.attacker && h.victim == resolved.victim)
                });

            let (contact, hit_dir) = match hit {
                Some(h) => (h.point, h.direction),
                None => (victim.position, -victim.facing),
            };
            let hit_matrix = oriented_world_matrix(contact, hit_dir);

            let mut spawned_any = false;
            if let Some(h) = hit
                && let Some(sub) = world.hit_damage(h)
            {
                let hp_ratio = if victim.max_health > 0.0 {
                    victim.health / victim.max_health
                } else {
                    1.0
                };
                for slot in sub.effects() {
                    if slot.effect_id < 0 {
                        continue;
                    }
                    if slot.place != 0 {
                        continue;
                    }
                    let mut eff_id = slot.effect_id as u32;
                    // Health-scaled hit spark offset from `Mob.cpp`:
                    // effect 0x14/0x15 shifts by +0x23 (25..50% HP) or +0x25 (<=25% HP).
                    if eff_id == 0x14 || eff_id == 0x15 {
                        if hp_ratio <= 0.25 {
                            eff_id += 0x25;
                        } else if hp_ratio <= 0.50 {
                            eff_id += 0x23;
                        }
                    }
                    let bone_mat = if slot.bone >= 0 {
                        lookup
                            .fighter_bone_by_slot(victim.id, slot.bone as u16)
                            .unwrap_or(hit_matrix)
                    } else {
                        hit_matrix
                    };
                    if vfx
                        .play(VfxSpawnRequest {
                            package: VfxPackageKey::BTL_CMN,
                            effect_id: eff_id,
                            world_matrix: bone_mat,
                            ..Default::default()
                        })
                        .is_some()
                    {
                        spawned_any = true;
                    }
                }
            }

            // Extra state-specific impact feedback (Just Guard, Guard Break / Stamina Break, Guard).
            if resolved.just_guarded {
                vfx.play(VfxSpawnRequest {
                    package: VfxPackageKey::BTL_CMN,
                    effect_id: JUST_GUARD_EFFECT,
                    world_matrix: hit_matrix,
                    ..Default::default()
                });
                spawned_any = true;
            } else if resolved.guard_broken || resolved.next_state == Some(MobStateId::GuardBreak) {
                vfx.play(VfxSpawnRequest {
                    package: VfxPackageKey::BTL_CMN,
                    effect_id: STAMINA_BREAK_EFFECT,
                    world_matrix: hit_matrix,
                    scale: 1.2,
                    ..Default::default()
                });
                spawned_any = true;
            } else if resolved.guarded && !spawned_any {
                vfx.play(VfxSpawnRequest {
                    package: VfxPackageKey::BTL_CMN,
                    effect_id: GUARD_HIT_EFFECT,
                    world_matrix: hit_matrix,
                    ..Default::default()
                });
                spawned_any = true;
            }

            if !spawned_any {
                vfx.play(VfxSpawnRequest {
                    package: VfxPackageKey::BTL_CMN,
                    effect_id: FALLBACK_HIT_EFFECT,
                    world_matrix: hit_matrix,
                    ..Default::default()
                });
            }
        }
    }

    fn emit_movement_speed_lines(&self, world: &BattleWorld, vfx: &mut VfxSystem) {
        for fighter in &world.fighters {
            let speed = fighter.velocity.length();
            let boosting = fighter.state.id == MobStateId::BoostDash;
            if !boosting && speed < SPEED_LINE_THRESHOLD {
                continue;
            }
            let dir = if speed > 0.02 {
                fighter.velocity / speed
            } else {
                fighter.facing.normalize_or(Vec3::NEG_Z)
            };
            let (color, count) = if boosting {
                (Vec4::new(0.75, 0.92, 1.0, 0.65), 3)
            } else {
                (Vec4::new(0.92, 0.96, 1.0, 0.45), 2)
            };
            vfx.emit_speed_lines(fighter.position, dir, speed * 60.0, color, count);
        }
    }
}

fn resolve_opponent(world: &BattleWorld, fighter_idx: usize) -> Option<&Fighter> {
    let me = world.fighters.get(fighter_idx)?;
    if fighter_idx == world.player_index
        && let Some(t) = world.lock_on_target.and_then(|i| world.fighters.get(i))
        && t.id != me.id
    {
        return Some(t);
    }
    world
        .fighters
        .iter()
        .filter(|other| other.id != me.id && other.team != me.team)
        .min_by(|a, b| {
            a.position
                .distance_squared(me.position)
                .total_cmp(&b.position.distance_squared(me.position))
        })
}

fn fighter_fallback_matrix(fighter: &Fighter) -> Mat4 {
    let yaw = (-fighter.facing.x).atan2(-fighter.facing.z);
    let feet = fighter.position - Vec3::Y * FIGHTER_HALF_HEIGHT;
    let turn = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(fighter.pitch);
    let middle = Vec3::Y * FIGHTER_HALF_HEIGHT;
    Mat4::from_rotation_translation(turn, feet + middle - turn * middle)
}

fn oriented_world_matrix(pos: Vec3, dir: Vec3) -> Mat4 {
    let fwd = dir.normalize_or(Vec3::Z);
    let rot = Quat::from_rotation_arc(Vec3::Z, fwd);
    Mat4::from_rotation_translation(rot, pos)
}
