//! Rollback-safe battle VFX observer (`MobAction::vf13`, `MobAction::vf29`,
//! `MobShareStateBoostDash`, `Mob::Func0E2620`, `Mob::Func0E1C30`).
//!
//! Watches [`BattleWorld`] read-only each rendered frame without ever mutating
//! simulation state, translating BAC Type `0x08` effects, BAC Type `0x13` &
//! boost-dash auras (`aura_setting.aur` + `BTL_AURA.eepk`), and `#BDM` hit /
//! guard / stamina-break effects into [`VfxSystem`] calls.

use std::collections::HashMap;

use glam::{EulerRot, Mat4, Quat, Vec3};
use toki_formats::aur::{AurFile, aura_type};
use toki_formats::bac::{BacAuraEffect, BacEffect, BacTypeItems};
use toki_formats::bdm::damage_type;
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
    aura_id: u32,
    chara_vfx_id: i32,
}

impl Default for WatchedFighter {
    fn default() -> Self {
        Self {
            action_id: -1,
            last_frame: -1,
            boost_aura_on: false,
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
}

impl Default for BattleVfxObserver {
    fn default() -> Self {
        Self {
            aur: None,
            stage_vfx_id: -1,
            last_tick: None,
            watched: HashMap::new(),
            rng: VfxRng(0xBADC_0FFE),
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
        for w in self.watched.values_mut() {
            w.action_id = -1;
            w.last_frame = -1;
            w.boost_aura_on = false;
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
        let tick = world.tick;
        let delta_ticks = match self.last_tick {
            None => {
                self.last_tick = Some(tick);
                0.0
            }
            Some(prev) if tick < prev => {
                // Rollback occurred: resync cursors without re-spawning one-shots.
                self.last_tick = Some(tick);
                for f in &world.fighters {
                    let w = self.watched.entry(f.id).or_default();
                    w.action_id = f.mob_action.action_id();
                    w.last_frame = f.mob_action.raw_frame();
                }
                0.0
            }
            Some(prev) => {
                self.last_tick = Some(tick);
                (tick - prev).min(4) as f32
            }
        };

        if delta_ticks > 0.0 {
            // 1. Observe per-fighter BAC effects & auras
            for (idx, fighter) in world.fighters.iter().enumerate() {
                self.observe_fighter(world, idx, fighter, owners, camera, vfx);
            }

            // 2. Observe hit sparks, guard flashes, and stamina breaks (`Mob::Func0E2620` / `0E1C30`)
            self.observe_hits(world, owners, camera, vfx);

            // 3. Advance all active particles, traces, objects, and color fades
            vfx.update(delta_ticks, owners, camera);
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

        let (prev_frame, aura_id, chara_vfx_id, prev_boost_aura) = {
            let w = self.watched.entry(fighter.id).or_default();
            let prev = if w.action_id != cur_action {
                w.action_id = cur_action;
                w.last_frame = -1;
                -1
            } else {
                w.last_frame
            };
            w.last_frame = cur_frame;
            (prev, w.aura_id, w.chara_vfx_id, w.boost_aura_on)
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
                                extra_euler: Vec3::ZERO,
                                ground_height: ground,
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
                                extra_euler: Vec3::ZERO,
                                ground_height: ground,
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
                                extra_euler: Vec3::ZERO,
                                ground_height: ground,
                            },
                            owners,
                            camera,
                        );
                    }
                }
            }
        }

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
                        self.trigger_bac_effect(
                            fighter,
                            item,
                            target_id,
                            chara_vfx_id,
                            owners,
                            camera,
                            vfx,
                        );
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

    #[allow(clippy::too_many_arguments)]
    fn trigger_bac_effect(
        &self,
        fighter: &Fighter,
        item: &BacEffect,
        target_id: Option<u32>,
        chara_vfx_id: i32,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        // `m_flags2c & 1` disables the effect (`MobAction.cpp::vf13`).
        if (item.flags & 0x01) != 0 || item.effect_id < 0 {
            return;
        }
        // `m_bank08 == 1`: stage ground effect, skipped while flying off-ground.
        if item.bank == 1 && fighter.altitude() > 2.0 {
            return;
        }

        let owner_id = if (item.flags & 0x04) != 0 {
            target_id.unwrap_or(fighter.id)
        } else {
            fighter.id
        };
        let Some(owner) = owners.get(&owner_id) else {
            return;
        };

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

        let (bank, package_id) = match item.bank {
            0 | 0x0A => (0, 0), // `BTL_CMN.eepk`
            1 => {
                if self.stage_vfx_id < 0 {
                    return;
                }
                (1, self.stage_vfx_id)
            }
            2 => {
                if chara_vfx_id < 0 {
                    return;
                }
                (2, chara_vfx_id)
            }
            _ => return,
        };

        vfx.play(
            &PlayVfxParams {
                bank,
                package_id,
                effect_id: item.effect_id as u32,
                owner_id: Some(owner_id),
                place,
                direction,
                extra_euler: Vec3::ZERO,
                ground_height: owner.ground_height,
            },
            owners,
            camera,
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
                extra_euler: Vec3::ZERO,
                ground_height: owner.map_or(0.0, |o| o.ground_height),
            },
            owners,
            camera,
        );
    }

    fn observe_hits(
        &mut self,
        world: &BattleWorld,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        for hit in &world.hits {
            let (Some(attacker), Some(victim)) = (
                world.fighters.get(hit.attacker),
                world.fighters.get(hit.victim),
            ) else {
                continue;
            };
            let victim_owner = owners.get(&victim.id);
            let floor = victim_owner.map_or(0.0, |o| o.ground_height) + 0.6;

            // `Mob::Func0E1C30`: clamp above floor, jitter sideways in camera
            // space, and pull 0.5m horizontally toward the camera.
            let mut pos = hit.point;
            if pos.y < floor {
                pos.y = floor;
            }
            let side_shift = self.rng.next_f32() * 0.5 - 0.25;
            let up_shift = self.rng.next_f32() * 0.5 - 0.25;
            pos += camera.right * side_shift + Vec3::Y * up_shift;
            let mut toward_cam = camera.position - pos;
            toward_cam.y = 0.0;
            pos += toward_cam.normalize_or(Vec3::ZERO) * 0.5;

            let ground = victim_owner.map_or(0.0, |o| o.ground_height);
            let dir = hit.direction.normalize_or(Vec3::NEG_Z);

            // Guard / Just Guard / Stamina Break overrides (`Mob::Func0E2620` & `0E1C30`)
            if matches!(
                victim.state.id,
                MobStateId::JustGuard | MobStateId::JustGuardDamage
            ) {
                vfx.play(
                    &PlayVfxParams {
                        bank: 0,
                        package_id: 0,
                        effect_id: 0x33,
                        owner_id: Some(victim.id),
                        place: pos,
                        direction: dir,
                        extra_euler: Vec3::ZERO,
                        ground_height: ground,
                    },
                    owners,
                    camera,
                );
                continue;
            }
            if victim.state.id == MobStateId::DamageGuard {
                vfx.play(
                    &PlayVfxParams {
                        bank: 0,
                        package_id: 0,
                        effect_id: 0x21,
                        owner_id: Some(victim.id),
                        place: pos,
                        direction: dir,
                        extra_euler: Vec3::ZERO,
                        ground_height: ground,
                    },
                    owners,
                    camera,
                );
                continue;
            }

            let bdm_sub = attacker
                .mob_action
                .active_bac()
                .bdm(hit.bank, hit.skill_slot)
                .and_then(|bdm| bdm.find(hit.bdm_entry_id as i32))
                .and_then(|e| e.sub_entries.get(hit.bdm_state as usize));

            let is_stamina_break = victim.state.id == MobStateId::GuardBreak
                || bdm_sub.is_some_and(|s| {
                    matches!(
                        s.damage_type,
                        damage_type::GUARD_BREAK
                            | damage_type::HEAVY_STAMINA_BREAK
                            | damage_type::FLOAT_STAMINA_BREAK
                    )
                });
            let Some(sub) = bdm_sub else {
                // Fallback default light hit spark (or `BTL_CMN:5` heavy impact for stamina break)
                vfx.play(
                    &PlayVfxParams {
                        bank: 0,
                        package_id: 0,
                        effect_id: if is_stamina_break { 5 } else { 0 },
                        owner_id: Some(victim.id),
                        place: pos,
                        direction: dir,
                        extra_euler: Vec3::ZERO,
                        ground_height: ground,
                    },
                    owners,
                    camera,
                );
                continue;
            };

            let hp_pct = if victim.max_health > 0.0 {
                victim.health / victim.max_health * 100.0
            } else {
                100.0
            };

            for slot in sub.hit_effects() {
                if slot.effect_id < 0 {
                    continue;
                }
                if slot.place != 0 {
                    continue;
                }
                let mut effect_id = slot.effect_id as u32;
                // `Mob::Func0E1C30`: health-tiered upgrade for `0x14`/`0x15`
                if effect_id == 0x14 || effect_id == 0x15 {
                    effect_id += if hp_pct > 50.0 {
                        0
                    } else if hp_pct > 25.0 {
                        0x23
                    } else {
                        0x25
                    };
                }
                vfx.play(
                    &PlayVfxParams {
                        bank: 0,
                        package_id: 0,
                        effect_id,
                        owner_id: Some(victim.id),
                        place: pos,
                        direction: dir,
                        extra_euler: Vec3::ZERO,
                        ground_height: ground,
                    },
                    owners,
                    camera,
                );
            }
        }
    }
}
