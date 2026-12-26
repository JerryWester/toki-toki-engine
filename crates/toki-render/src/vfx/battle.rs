//! Rollback-safe battle VFX observer (`MobAction::vf13`, `MobAction::vf29`,
//! `MobShareStateBoostDash`, `Mob::Func0E2620`, `Mob::Func0E1C30`).
//!
//! Watches [`BattleWorld`] read-only each rendered frame without ever mutating
//! simulation state, translating BAC Type `0x08` effects, BAC Type `0x13` &
//! boost-dash auras (`aura_setting.aur` + `BTL_AURA.eepk`), and `#BDM` hit /
//! guard / stamina-break effects into [`VfxSystem`] calls.
//!
//! Left out: the effects of skills (bank 3), the effects that go on while a status lasts
//! (`Mob::m_hitEffects28d0`), and the hits of giants.

use std::collections::HashMap;

use glam::{EulerRot, Mat4, Quat, Vec3};
use toki_formats::aur::{AurFile, aura_type};
use toki_formats::bac::{BacAuraEffect, BacEffect, BacEffectHold, BacTypeItems};
use toki_formats::bdm::BdmSubEntry;
use toki_sim::mob_action::{Trigger, item_trigger};
use toki_sim::mob_state::MobStateId;
use toki_sim::{BattleWorld, Fighter};

use crate::vfx::effect::{VfxCamera, VfxOwnerState, VfxRng};
use crate::vfx::{PlayVfxParams, VfxSystem};

/// Body bone slots (`Chara::m_node_slot4e0`, matching `toki-sim/src/pose.rs`).
const SLOT_BONES: [&str; 35] = [
    "b_C_Base",
    "b_C_Chest",
    "b_C_Head",
    "b_C_Neck1",
    "b_C_Pelvis",
    "b_C_Spine1",
    "b_C_Spine2",
    "b_R_Hand",
    "b_L_Hand",
    "b_R_Elbow",
    "b_L_Elbow",
    "b_R_Shoulder",
    "b_L_Shoulder",
    "b_R_Foot",
    "b_L_Foot",
    "b_R_Knee",
    "b_L_Knee",
    "g_C_Head",
    "g_C_Pelvis",
    "g_L_Foot",
    "g_L_Hand",
    "g_R_Foot",
    "g_R_Hand",
    "g_x_CAM",
    "g_x_LND",
    "h_L_Thumb3",
    "h_L_Index3",
    "h_L_Middle3",
    "h_L_Ring3",
    "h_L_Pinky3",
    "h_R_Thumb3",
    "h_R_Index3",
    "h_R_Middle3",
    "h_R_Ring3",
    "h_R_Pinky3",
];

/// `MobCharge::Step`: the effect of a charged attack (`kChargeEffect`), and how many frames into
/// the charge it shows (`kChargeEffectFrame`).
const CHARGE_EFFECT: u32 = 8;
const CHARGE_EFFECT_FRAME: i32 = 6;

/// Boost dash loop BAC IDs (`MobShareStateBoostDash::IsDashLoopBac`: `0x08..=0x0D`
/// in `BoostDash` state; Burst Dash `CMN.bac 213/214` triggers its own `Type 0x13` aura items).
fn is_boost_aura_action(state: MobStateId, action_id: i32) -> bool {
    if state == MobStateId::BoostDash {
        let local = if (1000..1100).contains(&action_id) {
            action_id - 1000
        } else {
            action_id
        };
        return matches!(local, 8..=13);
    }
    false
}

#[derive(Debug, Clone)]
struct WatchedFighter {
    action_id: i32,
    last_frame: i32,
    boost_aura_on: bool,
    /// The effect of the current charge has been shown (`MobCharge::m_isEffectDue30`).
    charge_shown: bool,
    aura_id: u32,
    chara_vfx_id: i32,
}

impl Default for WatchedFighter {
    fn default() -> Self {
        Self {
            action_id: -1,
            last_frame: -1,
            boost_aura_on: false,
            charge_shown: false,
            aura_id: 0,
            chara_vfx_id: -1,
        }
    }
}

/// Observes `BattleWorld` and dispatches accurate Xenoverse 2 VFX events.
pub struct BattleVfxObserver {
    aur: Option<AurFile>,
    stage_vfx_id: i32,
    last_tick: Option<u64>,
    watched: HashMap<u32, WatchedFighter>,
    rng: VfxRng,
    /// The last tick whose hits are in `hits`.
    noted_tick: Option<u64>,
    hits: Vec<NotedHit>,
}

/// What the effects of a hit need, taken down in the tick of the hit.
#[derive(Debug, Clone, Copy)]
struct NotedHit {
    attacker: u32,
    victim: u32,
    point: Vec3,
    direction: Vec3,
    /// The victim's armour took the hit.
    armored: bool,
    just_guarded: bool,
    /// The guard of the victim broke or, after a Just Guard, that of the attacker.
    guard_broken: bool,
    /// Health of the victim in percent.
    health: f32,
    data: Option<BdmSubEntry>,
}

impl Default for BattleVfxObserver {
    fn default() -> Self {
        Self {
            aur: None,
            stage_vfx_id: -1,
            last_tick: None,
            watched: HashMap::new(),
            rng: VfxRng(0xBADC_0FFE),
            noted_tick: None,
            hits: Vec::new(),
        }
    }
}

impl BattleVfxObserver {
    pub fn set_aur(&mut self, aur: AurFile) {
        self.aur = Some(aur);
    }

    pub fn set_stage_vfx_id(&mut self, id: i32) {
        self.stage_vfx_id = id;
    }

    /// Configures a fighter's aura preset (looked up via `aura_setting.aur`) and
    /// optional character `.eepk` ID in `vfx_spec.ers` group `2`.
    pub fn register_fighter(
        &mut self,
        fighter_id: u32,
        chara_cms_id: u32,
        costume: u32,
        chara_vfx_id: i32,
    ) {
        let aura_id = self
            .aur
            .as_ref()
            .and_then(|a| a.aura_id_for_chara(chara_cms_id, costume))
            .unwrap_or(0);
        let entry = self.watched.entry(fighter_id).or_default();
        entry.aura_id = aura_id;
        entry.chara_vfx_id = chara_vfx_id;
    }

    pub fn reset(&mut self) {
        self.last_tick = None;
        self.noted_tick = None;
        self.hits.clear();
        for w in self.watched.values_mut() {
            w.action_id = -1;
            w.last_frame = -1;
            w.boost_aura_on = false;
            w.charge_shown = false;
        }
    }

    /// Takes down the hits of a tick for the next frame that is drawn. Without it, only the
    /// hits of the last tick before each frame show their effects.
    pub fn note_tick(&mut self, world: &BattleWorld) {
        // A tick that a rollback runs again has shown its hits already.
        if self.noted_tick.is_some_and(|noted| world.tick <= noted) {
            return;
        }
        self.noted_tick = Some(world.tick);
        for resolved in &world.resolved_hits {
            let Some(hit) = world.hits.iter().find(|h| {
                h.hit_id == resolved.hit_id
                    && h.attacker == resolved.attacker
                    && h.victim == resolved.victim
            }) else {
                continue;
            };
            let (Some(attacker), Some(victim)) = (
                world.fighters.get(hit.attacker),
                world.fighters.get(hit.victim),
            ) else {
                continue;
            };
            let data = attacker
                .mob_action
                .active_bac()
                .bdm(hit.bank, hit.skill_slot)
                .and_then(|bdm| bdm.find(resolved.bdm_entry_id))
                .and_then(|e| e.sub_entries.get(usize::from(hit.bdm_state)))
                .copied();
            self.hits.push(NotedHit {
                attacker: attacker.id,
                victim: victim.id,
                point: hit.point,
                direction: hit.direction,
                armored: resolved.super_armored,
                just_guarded: resolved.just_guarded,
                guard_broken: resolved.guard_broken,
                health: if victim.max_health > 0.0 {
                    victim.health / victim.max_health * 100.0
                } else {
                    0.0
                },
                data,
            });
        }
    }

    /// Observes the latest simulation tick and advances `vfx`.
    pub fn observe_and_update(
        &mut self,
        world: &BattleWorld,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        self.note_tick(world);
        let tick = world.tick;
        let delta_ticks = match self.last_tick {
            None => {
                self.last_tick = Some(tick);
                0
            }
            Some(prev) if tick < prev => {
                // Rollback occurred: resync cursors without re-spawning one-shots.
                self.last_tick = Some(tick);
                for f in &world.fighters {
                    let w = self.watched.entry(f.id).or_default();
                    w.action_id = f.mob_action.action_id();
                    w.last_frame = f.mob_action.raw_frame();
                }
                0
            }
            Some(prev) => {
                self.last_tick = Some(tick);
                (tick - prev).min(4)
            }
        };

        if delta_ticks > 0 {
            // 1. Observe per-fighter BAC effects & auras
            for (idx, fighter) in world.fighters.iter().enumerate() {
                self.observe_fighter(world, idx, fighter, owners, camera, vfx);
            }

            // 2. Observe hit sparks, guard flashes, and stamina breaks (`Mob::Func0E2620` / `0E1C30`)
            self.play_hits(owners, camera, vfx);

            // 3. Advance all active particles, traces, objects, and color fades
            for _ in 0..delta_ticks {
                vfx.update(1.0, owners, camera);
            }
        }
    }

    fn observe_fighter(
        &mut self,
        world: &BattleWorld,
        fighter_idx: usize,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let cur_action = fighter.mob_action.action_id();
        let cur_frame = fighter.mob_action.raw_frame();
        let end_frame = fighter.mob_action.end_frame();

        let (prev_frame, aura_id, prev_boost_aura) = {
            let w = self.watched.entry(fighter.id).or_default();
            let prev = if w.action_id != cur_action {
                w.action_id = cur_action;
                w.last_frame = -1;
                w.charge_shown = false;
                -1
            } else {
                w.last_frame
            };
            w.last_frame = cur_frame;
            (prev, w.aura_id, w.boost_aura_on)
        };

        // --- Boost Dash / Burst Dash Aura (`MobShareStateBoostDash`) ---
        let want_boost_aura = is_boost_aura_action(fighter.state.id, cur_action);
        if want_boost_aura != prev_boost_aura {
            if let Some(w) = self.watched.get_mut(&fighter.id) {
                w.boost_aura_on = want_boost_aura;
            }
            if let Some(aur) = self.aur.as_ref().and_then(|a| a.aura(aura_id)) {
                let owner_state = owners.get(&fighter.id);
                let place = owner_state.map_or(fighter.position, |o| o.position);
                let dir = owner_state.map_or(fighter.facing, |o| o.forward);
                let ground = owner_state.map_or(0.0, |o| o.ground_height);
                if want_boost_aura {
                    if let Some(start_id) = aur.effect_id(aura_type::BOOST_START) {
                        vfx.play(
                            &PlayVfxParams {
                                bank: 0,
                                package_id: 1,
                                effect_id: start_id,
                                owner_id: Some(fighter.id),
                                place,
                                direction: dir,
                                ground_height: ground,
                                ..PlayVfxParams::default()
                            },
                            owners,
                            camera,
                        );
                    }
                    if let Some(loop_id) = aur.effect_id(aura_type::BOOST_LOOP) {
                        vfx.play(
                            &PlayVfxParams {
                                bank: 0,
                                package_id: 1,
                                effect_id: loop_id,
                                owner_id: Some(fighter.id),
                                place,
                                direction: dir,
                                ground_height: ground,
                                ..PlayVfxParams::default()
                            },
                            owners,
                            camera,
                        );
                    }
                } else {
                    if let Some(loop_id) = aur.effect_id(aura_type::BOOST_LOOP) {
                        vfx.stop_effect(fighter.id, Some((0, 1)), Some(loop_id), -1);
                    }
                    if let Some(start_id) = aur.effect_id(aura_type::BOOST_START) {
                        vfx.stop_effect(fighter.id, Some((0, 1)), Some(start_id), -1);
                    }
                    if let Some(end_id) = aur.effect_id(aura_type::BOOST_END) {
                        vfx.play(
                            &PlayVfxParams {
                                bank: 0,
                                package_id: 1,
                                effect_id: end_id,
                                owner_id: Some(fighter.id),
                                place,
                                direction: dir,
                                ground_height: ground,
                                ..PlayVfxParams::default()
                            },
                            owners,
                            camera,
                        );
                    }
                }
            }
        }

        self.observe_charge(fighter, owners, camera, vfx);

        // --- BAC Type 0x08 (`MobAction::vf13`) & Type 0x13 (`MobAction::vf29`) ---
        if cur_frame == prev_frame {
            return;
        }
        let Some(entry) = fighter.mob_action.entry() else {
            return;
        };

        let target_id = if fighter_idx == world.player_index {
            world
                .lock_on_target
                .and_then(|ti| world.fighters.get(ti))
                .map(|f| f.id)
        } else {
            world
                .fighters
                .iter()
                .find(|other| other.id != fighter.id && other.team != fighter.team)
                .map(|f| f.id)
        };

        for track in &entry.types {
            match track {
                BacTypeItems::Effect(items) => {
                    for item in items {
                        let trig = item_trigger(prev_frame, cur_frame, &item.hdr, end_frame);
                        if !matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            continue;
                        }
                        self.trigger_bac_effect(fighter, item, target_id, owners, camera, vfx);
                    }
                }
                BacTypeItems::EffectHold(items) => {
                    for item in items {
                        let trig = item_trigger(prev_frame, cur_frame, &item.hdr, end_frame);
                        if matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            self.trigger_bac_hold(fighter, item, vfx);
                        }
                    }
                }
                BacTypeItems::AuraEffect(items) => {
                    for item in items {
                        let trig = item_trigger(prev_frame, cur_frame, &item.hdr, end_frame);
                        if !matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            continue;
                        }
                        self.trigger_bac_aura(fighter, item, aura_id, owners, camera, vfx);
                    }
                }
                _ => {}
            }
        }
    }

    /// `MobCharge::Step` (0x140105a40): one effect at a bone, once an attack has been held for a
    /// moment. Attacks of skills do without it, but skills are not there yet.
    fn observe_charge(
        &mut self,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let watched = self.watched.entry(fighter.id).or_default();
        if !charge_effect_due(&mut watched.charge_shown, fighter.mob_action.charge_time()) {
            return;
        }
        let Some(owner) = owners.get(&fighter.id) else {
            return;
        };
        let bone = fighter.mob_action.entry().and_then(|entry| {
            entry.types.iter().find_map(|track| match track {
                BacTypeItems::ChargeA(items) => items.first().map(|item| item.param),
                _ => None,
            })
        });
        let place = bone
            .and_then(|bone| SLOT_BONES.get(usize::from(bone)))
            .and_then(|name| owner.find_bone_matrix(name))
            .unwrap_or(owner.world_matrix)
            .w_axis
            .truncate();
        vfx.play(
            &PlayVfxParams {
                effect_id: CHARGE_EFFECT,
                owner_id: Some(fighter.id),
                place,
                direction: Vec3::Y,
                ground_height: owner.ground_height,
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger_bac_effect(
        &self,
        fighter: &Fighter,
        item: &BacEffect,
        target_id: Option<u32>,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        // Frames that play again show only the effects with the flag 0x8 again.
        if (item.flags & 0x08) == 0 && fighter.mob_action.replay_count() > 0 {
            return;
        }
        // Left out: 0x02 tilts the direction by `Mob::m_effectTilt22d8`, 0x10 and 0x40 ask the
        // recorded cameras who is in view, 0x20 picks a side of the versus screen and 0x80 is
        // for the players of this machine. Effects of the stage are also skipped over a void.
        let owner_id = if (item.flags & 0x04) != 0 {
            target_id.unwrap_or(fighter.id)
        } else {
            fighter.id
        };
        let Some(owner) = owners.get(&owner_id) else {
            return;
        };
        let owner_chara_vfx_id = self.watched.get(&owner_id).map_or(-1, |w| w.chara_vfx_id);

        // Bone matrix + rotated local offset (`MobAction.cpp::vf13`)
        let bone_mat = SLOT_BONES
            .get(item.bone as usize)
            .and_then(|name| owner.find_bone_matrix(name))
            .unwrap_or(owner.world_matrix);
        let local_pos = Vec3::from(item.pos);
        let place = bone_mat.w_axis.truncate() + bone_mat.transform_vector3(local_pos);

        // Direction: `(world * rot(item.rot)) * (0, 0, -1)` (`EulerRot::ZYX`)
        let rot = Mat4::from_quat(Quat::from_euler(
            EulerRot::ZYX,
            item.rot[2],
            item.rot[1],
            item.rot[0],
        ));
        let turned = owner.world_matrix * rot;
        let direction = turned
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or(owner.forward);

        let (bank, package_id) = package(
            self.stage_vfx_id,
            i32::from(item.bank),
            item.skill_id,
            owner_chara_vfx_id,
        );
        let effect_id = u32::try_from(item.effect_id).ok();
        // With the flag 1 `Vfx::Manager::Play` stops the effect instead; no id means all of them.
        if (item.flags & 1) != 0 {
            vfx.stop_effect(owner_id, Some((bank, package_id)), effect_id, -1);
            return;
        }
        let Some(effect_id) = effect_id else {
            return;
        };
        vfx.play(
            &PlayVfxParams {
                bank,
                package_id,
                effect_id,
                owner_id: Some(owner_id),
                place,
                direction,
                ground_height: owner.ground_height,
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    /// `MobAction::vf36` (BAC type 0x1b): holds effects in place for a while.
    fn trigger_bac_hold(&self, fighter: &Fighter, item: &BacEffectHold, vfx: &mut VfxSystem) {
        if item.hdr.duration == 0 {
            return;
        }
        let chara = self.watched.get(&fighter.id).map_or(-1, |w| w.chara_vfx_id);
        let package = package(
            self.stage_vfx_id,
            i32::from(item.bank),
            i32::from(item.package_id),
            chara,
        );
        let (hold, frames) = item.hold();
        vfx.hold_effect(
            fighter.id,
            package,
            u32::try_from(item.effect_id).ok(),
            hold,
            f32::from(frames),
        );
    }

    fn trigger_bac_aura(
        &self,
        fighter: &Fighter,
        item: &BacAuraEffect,
        aura_id: u32,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let Some(aur) = self.aur.as_ref().and_then(|a| a.aura(aura_id)) else {
            return;
        };
        let Some(effect_id) = aur.effect_id(item.aura_type as usize) else {
            return;
        };
        // Bit 0 of `BacType13AuraEffect::m_flags0a` stops the aura effect.
        if (item.flags & 1) != 0 {
            vfx.stop_effect(fighter.id, Some((0, 1)), Some(effect_id), -1);
            return;
        }
        let owner = owners.get(&fighter.id);
        vfx.play(
            &PlayVfxParams {
                bank: 0,
                package_id: 1,
                effect_id,
                owner_id: Some(fighter.id),
                place: owner.map_or(fighter.position, |o| o.position),
                direction: owner.map_or(fighter.facing, |o| o.forward),
                ground_height: owner.map_or(0.0, |o| o.ground_height),
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    fn play_hits(
        &mut self,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        for hit in std::mem::take(&mut self.hits) {
            let Some(owner) = owners.get(&hit.victim) else {
                continue;
            };
            let chara_vfx_id = self.watched.get(&hit.victim).map_or(-1, |w| w.chara_vfx_id);
            let mut play = |(bank, package_id), effect_id, place, direction, replace_near| {
                vfx.play(
                    &PlayVfxParams {
                        bank,
                        package_id,
                        effect_id,
                        owner_id: Some(hit.victim),
                        place,
                        direction,
                        ground_height: owner.ground_height,
                        replace_near,
                        ..PlayVfxParams::default()
                    },
                    owners,
                    camera,
                );
            };

            // `Mob::Func0E2620` and `Mob::Func0E1C30`.
            if let Some(data) = hit.data {
                let place = hit_effect_place(hit.point, owner.ground_height, camera, &mut self.rng);
                for slot in data.hit_effects() {
                    let Ok(mut effect_id) = u32::try_from(slot.effect_id) else {
                        continue;
                    };
                    let mut bank = slot.bank;
                    let mut package_id = i32::from(slot.package_id);
                    if hit.armored && data.damage_type != 0x22 {
                        (bank, package_id, effect_id) = (0, 0, 0x21);
                    }
                    let mut replace_near = true;
                    if bank == 0 {
                        replace_near = package_id > 0 || !is_world_effect(effect_id);
                        // Three strengths, by the health that is left.
                        if effect_id == 0x14 || effect_id == 0x15 {
                            effect_id += if hit.health > 50.0 {
                                0
                            } else if hit.health > 25.0 {
                                0x23
                            } else {
                                0x25
                            };
                        }
                    }
                    match data.damage_type {
                        // Only the effects that go on with the status.
                        0x0E..=0x11 | 0x1F => {}
                        // 0x33 when a skill answers the hit (`Mob::IsAnswered`); skills are not
                        // there yet.
                        0x20 => play((0, 6), 0x32, place, hit.direction, replace_near),
                        0x21 => play((0, 6), 0x46, place, hit.direction, replace_near),
                        _ => play(
                            package(self.stage_vfx_id, bank, package_id, chara_vfx_id),
                            effect_id,
                            place,
                            hit.direction,
                            replace_near,
                        ),
                    }
                }
            }

            if hit.just_guarded {
                // `MobShareStateJustGuard::OnEnter`.
                play((0, 0), 0x20, owner.position, Vec3::ZERO, false);
                play(
                    (1, self.stage_vfx_id),
                    0x244,
                    owner.position,
                    Vec3::ZERO,
                    false,
                );
            }
            if hit.guard_broken {
                // `MobShareStateGuardBreak::OnEnter`; its camera effect 0x2a is not there yet.
                let broken = if hit.just_guarded {
                    hit.attacker
                } else {
                    hit.victim
                };
                if let Some(owner) = owners.get(&broken) {
                    vfx.play(
                        &PlayVfxParams {
                            effect_id: 0x22,
                            owner_id: Some(broken),
                            place: owner.position,
                            ground_height: owner.ground_height,
                            ..PlayVfxParams::default()
                        },
                        owners,
                        camera,
                    );
                }
            }
        }
    }
}

/// Whether a charge that has lasted for `time` frames shows its effect now; once for each charge.
fn charge_effect_due(shown: &mut bool, time: Option<i32>) -> bool {
    let Some(time) = time else {
        *shown = false;
        return false;
    };
    time >= CHARGE_EFFECT_FRAME && !std::mem::replace(shown, true)
}

/// `Vfx::Manager::Play`: the package that a bank and an id stand for.
fn package(stage_vfx_id: i32, bank: i32, id: i32, chara_vfx_id: i32) -> (i16, i32) {
    let id = match bank {
        1 => stage_vfx_id,
        _ if id >= 0 => id,
        11 => stage_vfx_id,
        2 => chara_vfx_id,
        _ => 0,
    };
    (bank as i16, id)
}

/// `MobIsWorldEffect`: effects that several hits near each other may each show.
fn is_world_effect(effect_id: u32) -> bool {
    matches!(
        effect_id,
        103 | 104
            | 113
            | 114
            | 123
            | 124
            | 133
            | 134
            | 143
            | 144
            | 153
            | 154
            | 163
            | 164
            | 173
            | 174
    )
}

/// Where the effects of a hit go (`Mob::Func0E1C30`): not below 0.6 m, moved a little at random
/// and half a metre towards the camera.
fn hit_effect_place(point: Vec3, ground: f32, camera: &VfxCamera, rng: &mut VfxRng) -> Vec3 {
    let mut place = point;
    place.y = place.y.max(ground + 0.6);
    // The game multiplies the shift with the sideways direction for each axis.
    let side = (-camera.forward).cross(camera.up);
    let sideways = rng.next_f32() * 0.5 - 0.25;
    let upwards = rng.next_f32() * 0.5 - 0.25;
    place += Vec3::new(sideways, upwards, sideways) * side;
    let mut way = (camera.position - place).normalize_or_zero() * 0.5;
    way.y = 0.0;
    place + way
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banks_choose_their_package() {
        assert_eq!(package(7, 0, 6, 3), (0, 6));
        assert_eq!(package(7, 0, -1, 3), (0, 0));
        // The stage's bank always means the current stage.
        assert_eq!(package(7, 1, 5, 3), (1, 7));
        assert_eq!(package(7, 11, 5, 3), (11, 5));
        assert_eq!(package(7, 11, -1, 3), (11, 7));
        assert_eq!(package(7, 2, -1, 3), (2, 3));
        assert_eq!(package(7, 2, 40, 3), (2, 40));
    }

    #[test]
    fn a_charge_shows_its_effect_once() {
        let mut shown = false;
        let mut run = |times: &[Option<i32>]| {
            times
                .iter()
                .filter(|&&time| charge_effect_due(&mut shown, time))
                .count()
        };
        assert_eq!(run(&[None, Some(0), Some(5), None]), 0, "let go early");
        // Frames that are not drawn may skip the exact one.
        assert_eq!(run(&[Some(0), Some(5), Some(7), Some(8), Some(29)]), 1);
        assert_eq!(run(&[None, Some(0), Some(6)]), 1, "the next charge");
    }

    #[test]
    fn hit_effects_stay_above_the_ground_and_come_closer() {
        let eye = Vec3::new(0.0, 1.0, -10.0);
        let camera = VfxCamera::from_view_proj(Mat4::from_translation(-eye), Mat4::IDENTITY, eye);
        let mut rng = VfxRng(9);
        for _ in 0..50 {
            let place = hit_effect_place(Vec3::ZERO, 0.0, &camera, &mut rng);
            assert!((place.y - 0.6).abs() < 1e-6);
            assert!(place.x.abs() < 0.3);
            assert!(place.z < -0.45 && place.z > -0.51);
        }
    }
}
