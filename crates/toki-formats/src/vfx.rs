//! Pure-Rust parsers for Dragon Ball Xenoverse 2 VFX formats:
//! - `#ERS` (`data/vfx/vfx_spec.ers`): VFX package registry mapping `(bank, id)` to `.eepk` paths
//! - `#AUR` (`data/system/aura_setting.aur`): character aura definitions & `BTL_AURA.eepk` effect slots
//! - `#EPK` (`.eepk`): effect packages linking resource containers and spawn lists
//! - `#EMP` (inside `.pbind.emb`): hierarchical particle emitters, visuals, tracks, and flipbooks
//! - `#ETR` (inside `.tbind.emb`): ribbon/tube trace emitters and animated edge tracks
//! - `#ECF` (inside `.cbind.emb`): character color-fade descriptions
//!
//! Layouts verified against `dbxv2_slop_decomp` (`EmParticleEngine.h`, `EmTrace.h`,
//! `Effect.h`, `ResourceContainer.cpp`) and real files in `orig/data.cpk`.

use std::collections::HashMap;

use crate::bin_util::*;
use crate::dds::{RgbaImage, decode_dds};
use crate::emb::{Emb, Emm, EmmMaterial};
use crate::{FormatError, Result};

// ============================================================================
// #ERS — VFX Spec Registry (`data/vfx/vfx_spec.ers`)
// ============================================================================

#[derive(Debug, Clone)]
pub struct ErsEntry {
    pub id: u16,
    pub name: String,
    /// Relative path from `data/vfx/` (e.g. `cmn/BTL_CMN.eepk`).
    pub path: String,
}

impl ErsEntry {
    /// Full CPK path under `data/vfx/`.
    pub fn cpk_path(&self) -> String {
        if self.path.starts_with("data/") {
            self.path.clone()
        } else {
            format!("data/vfx/{}", self.path.trim_start_matches('/'))
        }
    }
}

#[derive(Debug, Clone)]
pub struct ErsGroup {
    pub group_id: u32,
    pub entries: Vec<ErsEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct ErsFile {
    pub groups: Vec<ErsGroup>,
}

impl ErsFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#ERS")?;
        let group_count = u16_at(d, 0x0C)? as usize;
        let groups_offset = u32_at(d, 0x14)? as usize;
        let mut groups = Vec::with_capacity(group_count);

        for g in 0..group_count {
            let g_off = u32_at(d, groups_offset + g * 4)? as usize;
            if g_off == 0 {
                continue;
            }
            let group_id = u32_at(d, g_off)?;
            let entry_count = u16_at(d, g_off + 0x0A)? as usize;
            let entries_off = u32_at(d, g_off + 0x0C)? as usize;
            let mut entries = Vec::with_capacity(entry_count);

            if entries_off != 0 {
                for e in 0..entry_count {
                    let e_rel = u32_at(d, g_off + entries_off + e * 4)? as usize;
                    if e_rel == 0 {
                        continue;
                    }
                    let eo = g_off + e_rel;
                    let id = u16_at(d, eo)?;
                    let name = fixed_str_at(d, eo + 0x04, 8)?;
                    let path_rel = u32_at(d, eo + 0x0C)? as usize;
                    let path = if path_rel != 0 {
                        cstr_at(d, eo + path_rel)?
                    } else {
                        String::new()
                    };
                    entries.push(ErsEntry { id, name, path });
                }
            }
            groups.push(ErsGroup { group_id, entries });
        }

        Ok(Self { groups })
    }

    pub fn find(&self, group_id: u32, entry_id: u16) -> Option<&ErsEntry> {
        self.groups
            .iter()
            .find(|g| g.group_id == group_id)?
            .entries
            .iter()
            .find(|e| e.id == entry_id)
    }

    pub fn find_by_name(&self, name: &str) -> Option<&ErsEntry> {
        self.groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }
}

// ============================================================================
// #AUR — Aura Settings (`data/system/aura_setting.aur`)
// ============================================================================

/// Standard aura slot types in `aura_setting.aur` (matching `BacType13AuraEffect::aura_type`).
pub mod aura_slot {
    pub const BOOST_START: u32 = 0;
    pub const BOOST_LOOP: u32 = 1;
    pub const BOOST_END: u32 = 2;
    pub const KIAI_CHARGE: u32 = 3;
    pub const KIRYOKU_MAX: u32 = 4;
    pub const HENSHIN_START: u32 = 5;
    pub const HENSHIN_END: u32 = 6;
}

#[derive(Debug, Clone)]
pub struct AuraEntry {
    pub id: u32,
    pub unk04: u32,
    /// `(slot_type, effect_id)` pairs into `BTL_AURA.eepk` (`effect_id < 0` means none).
    pub slots: Vec<(u32, i32)>,
}

impl AuraEntry {
    pub fn effect_id(&self, slot_type: u32) -> Option<u32> {
        self.slots
            .iter()
            .find(|(ty, _)| *ty == slot_type)
            .and_then(|&(_, id)| (id >= 0).then_some(id as u32))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CharaAuraEntry {
    pub chara_id: u32,
    pub costume: u32,
    pub aura_id: u32,
    pub glare: u32,
}

#[derive(Debug, Clone, Default)]
pub struct AurFile {
    pub auras: Vec<AuraEntry>,
    pub effect_types: Vec<String>,
    pub chara_auras: Vec<CharaAuraEntry>,
}

impl AurFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#AUR")?;
        let aura_count = u32_at(d, 0x08)? as usize;
        let aura_offset = u32_at(d, 0x0C)? as usize;
        let type_count = u32_at(d, 0x10)? as usize;
        let type_offset = u32_at(d, 0x14)? as usize;
        let chara_count = u32_at(d, 0x18)? as usize;
        let chara_offset = u32_at(d, 0x1C)? as usize;

        let mut auras = Vec::with_capacity(aura_count);
        for i in 0..aura_count {
            let o = aura_offset + i * 0x10;
            let id = u32_at(d, o)?;
            let unk04 = u32_at(d, o + 0x04)?;
            let slot_count = u32_at(d, o + 0x08)? as usize;
            let slots_off = u32_at(d, o + 0x0C)? as usize;
            let mut slots = Vec::with_capacity(slot_count);
            if slots_off != 0 {
                for s in 0..slot_count {
                    let so = slots_off + s * 8;
                    let slot_ty = u32_at(d, so)?;
                    let effect_id = i32_at(d, so + 4)?;
                    slots.push((slot_ty, effect_id));
                }
            }
            auras.push(AuraEntry { id, unk04, slots });
        }

        let mut effect_types = Vec::with_capacity(type_count);
        if type_offset != 0 {
            for i in 0..type_count {
                let s_off = u32_at(d, type_offset + i * 4)? as usize;
                let s = if s_off != 0 {
                    cstr_at(d, s_off)?
                } else {
                    String::new()
                };
                effect_types.push(s);
            }
        }

        let mut chara_auras = Vec::with_capacity(chara_count);
        if chara_offset != 0 {
            for i in 0..chara_count {
                let o = chara_offset + i * 0x10;
                chara_auras.push(CharaAuraEntry {
                    chara_id: u32_at(d, o)?,
                    costume: u32_at(d, o + 0x04)?,
                    aura_id: u32_at(d, o + 0x08)?,
                    glare: u32_at(d, o + 0x0C)?,
                });
            }
        }

        Ok(Self {
            auras,
            effect_types,
            chara_auras,
        })
    }

    pub fn aura(&self, aura_id: u32) -> Option<&AuraEntry> {
        self.auras.iter().find(|a| a.id == aura_id)
    }

    /// Looks up the aura ID for `(chara_id, costume)`, falling back to `costume == 0`
    /// or `0` (standard white/blue boost aura) if not explicitly listed.
    pub fn aura_id_for_chara(&self, chara_id: u32, costume: u32) -> u32 {
        if let Some(e) = self
            .chara_auras
            .iter()
            .find(|c| c.chara_id == chara_id && c.costume == costume)
        {
            return e.aura_id;
        }
        if let Some(e) = self
            .chara_auras
            .iter()
            .find(|c| c.chara_id == chara_id && c.costume == 0)
        {
            return e.aura_id;
        }
        if let Some(e) = self.chara_auras.iter().find(|c| c.chara_id == chara_id) {
            return e.aura_id;
        }
        0
    }
}

// ============================================================================
// #EPK — Effect Package (`.eepk`)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EepkAssetKind {
    Object = 0,
    Particle = 1,
    Trace = 2,
    LightMotion = 3,
    ColorFade = 4,
    MassiveParticle = 5,
    Unknown = 255,
}

impl From<u8> for EepkAssetKind {
    fn from(v: u8) -> Self {
        match v {
            0 => Self::Object,
            1 => Self::Particle,
            2 => Self::Trace,
            3 => Self::LightMotion,
            4 => Self::ColorFade,
            5 => Self::MassiveParticle,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EepkPoolElement {
    pub names: Vec<(i8, String)>,
}

#[derive(Debug, Clone)]
pub struct EepkContainer {
    pub pool_counts: [i32; 4],
    pub kind: EepkAssetKind,
    pub collection_file: Option<String>,
    pub material_file: Option<String>,
    pub texture_file: Option<String>,
    pub elements: Vec<EepkPoolElement>,
}

#[derive(Debug, Clone)]
pub struct EepkSpawn {
    pub asset_index: u16,
    pub asset_kind: EepkAssetKind,
    pub attach_type: u8,
    pub orientation_mode: u8,
    pub release_mode: u8,
    pub axis: u8,
    pub offset_scale: f32,
    pub delay_frames: i16,
    pub motion_id: u16,
    pub flags20: u32,
    pub flags24: u32,
    pub pos_offset: [f32; 3],
    pub rot_min: [f32; 3],
    pub rot_max: [f32; 3],
    pub scale_min: f32,
    pub scale_max: f32,
    pub fade_near: f32,
    pub fade_far: f32,
    pub loop_start: i16,
    pub loop_end: i16,
    pub bone_name: String,
}

#[derive(Debug, Clone)]
pub struct EepkEffect {
    pub effect_id: u32,
    pub spawns: Vec<EepkSpawn>,
}

#[derive(Debug, Clone, Default)]
pub struct EepkFile {
    pub containers: Vec<EepkContainer>,
    pub effects: Vec<EepkEffect>,
    effect_lookup: HashMap<u32, usize>,
}

impl EepkFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#EPK")?;
        let container_count = u16_at(d, 0x0C)? as usize;
        let effect_count = u16_at(d, 0x0E)? as usize;
        let containers_off = u32_at(d, 0x10)? as usize;
        let effects_off = u32_at(d, 0x14)? as usize;

        let mut containers = Vec::with_capacity(container_count);
        for i in 0..container_count {
            let co = containers_off + i * 0x30;
            let pool_counts = [
                i32_at(d, co)?,
                i32_at(d, co + 0x04)?,
                i32_at(d, co + 0x08)?,
                i32_at(d, co + 0x0C)?,
            ];
            let kind = EepkAssetKind::from(u8_at(d, co + 0x10)?);
            let elem_count = u16_at(d, co + 0x1E)? as usize;
            let elem_rel = u32_at(d, co + 0x20)? as usize;
            let coll_rel = u32_at(d, co + 0x24)? as usize;
            let mat_rel = u32_at(d, co + 0x28)? as usize;
            let tex_rel = u32_at(d, co + 0x2C)? as usize;

            let opt_str = |rel: usize| -> Result<Option<String>> {
                if rel == 0 {
                    Ok(None)
                } else {
                    let s = cstr_at(d, co + rel)?;
                    Ok((!s.is_empty()).then_some(s))
                }
            };

            let mut elements = Vec::with_capacity(elem_count);
            if elem_rel != 0 {
                let elem_base = co + elem_rel;
                for e in 0..elem_count {
                    let eo = elem_base + e * 12;
                    let name_count = u8_at(d, eo + 3)? as usize;
                    let kinds_rel = u32_at(d, eo + 4)? as usize;
                    let names_rel = u32_at(d, eo + 8)? as usize;
                    let mut names = Vec::with_capacity(name_count);
                    if names_rel != 0 {
                        for n in 0..name_count {
                            let k = if kinds_rel != 0 {
                                u8_at(d, eo + kinds_rel + n)? as i8
                            } else {
                                -1
                            };
                            let str_rel = u32_at(d, eo + names_rel + n * 4)? as usize;
                            let name = if str_rel != 0 {
                                cstr_at(d, eo + str_rel)?
                            } else {
                                String::new()
                            };
                            names.push((k, name));
                        }
                    }
                    elements.push(EepkPoolElement { names });
                }
            }

            containers.push(EepkContainer {
                pool_counts,
                kind,
                collection_file: opt_str(coll_rel)?,
                material_file: opt_str(mat_rel)?,
                texture_file: opt_str(tex_rel)?,
                elements,
            });
        }

        let mut effects = Vec::new();
        let mut effect_lookup = HashMap::new();
        if effects_off != 0 {
            for i in 0..effect_count {
                let e_off = u32_at(d, effects_off + i * 4)? as usize;
                if e_off == 0 {
                    continue;
                }
                let effect_id = u32_at(d, e_off)?;
                let spawn_count = u16_at(d, e_off + 0x0A)? as usize;
                let spawns_rel = u32_at(d, e_off + 0x0C)? as usize;
                let mut spawns = Vec::with_capacity(spawn_count);
                if spawns_rel != 0 {
                    let base = e_off + spawns_rel;
                    for s in 0..spawn_count {
                        let so = base + s * 0x64;
                        let bone_rel = u32_at(d, so + 0x60)? as usize;
                        let bone_name = if bone_rel != 0 {
                            cstr_at(d, so + bone_rel)?
                        } else {
                            String::new()
                        };
                        spawns.push(EepkSpawn {
                            asset_index: u16_at(d, so)?,
                            asset_kind: EepkAssetKind::from(u8_at(d, so + 0x02)?),
                            attach_type: u8_at(d, so + 0x03)?,
                            orientation_mode: u8_at(d, so + 0x04)?,
                            release_mode: u8_at(d, so + 0x05)?,
                            axis: u8_at(d, so + 0x06)?,
                            offset_scale: f32_at(d, so + 0x18)?,
                            delay_frames: i16_at(d, so + 0x1C)?,
                            motion_id: u16_at(d, so + 0x1E)?,
                            flags20: u32_at(d, so + 0x20)?,
                            flags24: u32_at(d, so + 0x24)?,
                            pos_offset: f32s_at::<3>(d, so + 0x28)?,
                            rot_min: f32s_at::<3>(d, so + 0x34)?,
                            rot_max: f32s_at::<3>(d, so + 0x40)?,
                            scale_min: f32_at(d, so + 0x4C)?,
                            scale_max: f32_at(d, so + 0x50)?,
                            fade_near: f32_at(d, so + 0x54)?,
                            fade_far: f32_at(d, so + 0x58)?,
                            loop_start: i16_at(d, so + 0x5C)?,
                            loop_end: i16_at(d, so + 0x5E)?,
                            bone_name,
                        });
                    }
                }
                let idx = effects.len();
                effect_lookup.insert(effect_id, idx);
                effects.push(EepkEffect { effect_id, spawns });
            }
        }

        Ok(Self {
            containers,
            effects,
            effect_lookup,
        })
    }

    pub fn effect(&self, effect_id: u32) -> Option<&EepkEffect> {
        self.effect_lookup
            .get(&effect_id)
            .map(|&i| &self.effects[i])
    }

    pub fn container(&self, kind: EepkAssetKind) -> Option<&EepkContainer> {
        self.containers.iter().find(|c| c.kind == kind)
    }
}

// ============================================================================
// #EMP — Particle Tree (`.emp` inside `.pbind.emb`)
// ============================================================================

pub mod emp_node_flag {
    pub const LOOP: u32 = 0x0000_0002;
    pub const ALONG_VELOCITY: u32 = 0x0000_0010;
    pub const HIDDEN: u32 = 0x0000_0800;
    pub const SIZES: u32 = 0x0000_1000;
    pub const SIZE_RANGES: u32 = 0x0000_2000;
    pub const COLOR2: u32 = 0x0000_4000;
    pub const SAME_X: u32 = 0x0000_8000;
    pub const SAME_Y: u32 = 0x0001_0000;
    pub const SAME_Z: u32 = 0x0002_0000;
    pub const BOTH_WAYS: u32 = 0x0010_0000;
    pub const RANDOM_AXIS: u32 = 0x0040_0000;
}

pub mod emp_node_type {
    pub const EMPTY: u16 = 0x000;
    pub const EMIT_POINT: u16 = 0x100;
    pub const EMIT_SPHERE: u16 = 0x101;
    pub const EMIT_BOX: u16 = 0x102;
    pub const EMIT_CYLINDER: u16 = 0x103;
    pub const EMIT_RING: u16 = 0x104;
    pub const BILLBOARD: u16 = 0x200;
    pub const STREAK: u16 = 0x201;
    pub const QUAD: u16 = 0x202;
    pub const TRAIL: u16 = 0x203;
    pub const MESH: u16 = 0x204;
    pub const CONE: u16 = 0x205;
}

#[derive(Debug, Clone)]
pub struct EmpTrack {
    /// Parameter slot:
    /// - Emitters (`0x100..=0x104`): `0=pos`, `1=rot`, `2=emit`
    /// - Visuals (`0x200..=0x205`): `0=pos`, `1=rot/angle_speed`, `2=size`, `3=color`, `4=color2`
    pub parameter: u8,
    pub component: u8,
    pub random_range: f32,
    /// `(time_percent_0_to_100, value)` pairs.
    pub keys: Vec<(u16, f32)>,
}

impl EmpTrack {
    /// Samples the track at `t_percent` in `[0.0, 100.0]`.
    pub fn sample(&self, t_percent: f32) -> Option<f32> {
        if self.keys.is_empty() {
            return None;
        }
        if self.keys.len() == 1 || t_percent <= self.keys[0].0 as f32 {
            return Some(self.keys[0].1);
        }
        let last = self.keys[self.keys.len() - 1];
        if t_percent >= last.0 as f32 {
            return Some(last.1);
        }
        for pair in self.keys.windows(2) {
            let (t0, v0) = (pair[0].0 as f32, pair[0].1);
            let (t1, v1) = (pair[1].0 as f32, pair[1].1);
            if t_percent <= t1 {
                let dt = t1 - t0;
                if dt <= 0.0 {
                    return Some(v1);
                }
                let f = ((t_percent - t0) / dt).clamp(0.0, 1.0);
                return Some(v0 + (v1 - v0) * f);
            }
        }
        Some(last.1)
    }
}

#[derive(Debug, Clone, Default)]
pub struct EmpAnimation {
    pub tracks: Vec<EmpTrack>,
}

#[derive(Debug, Clone, Copy)]
pub struct EmpTextureFrame {
    pub duration: i16,
    pub rect: [f32; 4],
}

#[derive(Debug, Clone)]
pub enum EmpTextureMode {
    Fixed { rect: [f32; 4] },
    Scroll { speed: [f32; 2] },
    Frames { frames: Vec<EmpTextureFrame> },
}

#[derive(Debug, Clone)]
pub struct EmpTexture {
    pub texture_index: u8,
    pub flags: u8,
    pub address_u: u8,
    pub address_v: u8,
    pub mirror_x: u8,
    pub mirror_y: u8,
    pub mode: EmpTextureMode,
}

#[derive(Debug, Clone)]
pub struct EmpNode {
    pub name: String,
    pub node_flags: u32,
    pub node_type: u16,
    pub start_delay: i16,
    pub life: i16,
    pub life_random: i16,
    pub interval: u8,
    pub interval_random: u8,
    pub amount: i16,
    pub amount_random: i16,
    pub position: [f32; 3],
    pub position_range: [f32; 3],
    pub rotation: [f32; 3],
    pub rotation_range: [f32; 3],
    pub animation: EmpAnimation,
    pub extra_animations: Vec<EmpAnimation>,
    /// Valid for emitter nodes `0x100..=0x104`: `[(value, range); 3]`.
    pub emit_params: [(f32, f32); 3],
    /// Valid for visual nodes `0x200..=0x205`.
    pub batch_order: u32,
    pub material_index: i16,
    pub textures: Vec<EmpTexture>,
    pub size: [f32; 3],
    pub size_range: [f32; 3],
    pub color: [f32; 4],
    pub color_range: [f32; 4],
    pub color2: [f32; 4],
    pub angle: f32,
    pub angle_range: f32,
    pub angle_speed: f32,
    pub angle_speed_range: f32,
    pub axis: [f32; 3],
    pub segment_count: i16,
    pub children: Vec<EmpNode>,
}

impl EmpNode {
    pub fn is_visual(&self) -> bool {
        (self.node_type & 0x200) != 0
    }

    pub fn is_emitter(&self) -> bool {
        (self.node_type & 0xF00) == 0x100
    }
}

#[derive(Debug, Clone)]
pub struct EmpFile {
    pub version: u16,
    pub flags: u8,
    pub roots: Vec<EmpNode>,
}

impl EmpFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#EMP")?;
        let version = u16_at(d, 0x08)?;
        let flags = u8_at(d, 0x0A)?;
        let root_off = u32_at(d, 0x10)? as usize;

        let mut roots = Vec::new();
        if root_off != 0 && root_off < d.len() {
            parse_emp_siblings(d, root_off, 0, &mut roots)?;
        }
        Ok(Self {
            version,
            flags,
            roots,
        })
    }
}

fn parse_emp_siblings(d: &[u8], start: usize, depth: usize, out: &mut Vec<EmpNode>) -> Result<()> {
    if depth > 32 {
        return Err(FormatError::Unsupported("EMP node hierarchy too deep"));
    }
    let mut cur = start;
    let mut guard = 0usize;
    while cur != 0 && cur + 0xA0 <= d.len() && guard < 1024 {
        guard += 1;
        let next_rel = u32_at(d, cur + 0x98)? as usize;
        out.push(parse_emp_node(d, cur, depth)?);
        cur = if next_rel != 0 { cur + next_rel } else { 0 };
    }
    Ok(())
}

fn parse_emp_animation(d: &[u8], anim_off: usize) -> Result<EmpAnimation> {
    if anim_off + 8 > d.len() {
        return Ok(EmpAnimation::default());
    }
    let track_count = u16_at(d, anim_off + 2)? as usize;
    let tracks_rel = u32_at(d, anim_off + 4)? as usize;
    let mut tracks = Vec::with_capacity(track_count);
    if tracks_rel != 0 {
        let base = anim_off + tracks_rel;
        for i in 0..track_count {
            let to = base + i * 0x10;
            if to + 0x10 > d.len() {
                break;
            }
            let parameter = u8_at(d, to)?;
            let component = u8_at(d, to + 1)? & 0x0F;
            let random_range = f32_at(d, to + 4)?;
            let key_count = u16_at(d, to + 0x0A)? as usize;
            let keys_rel = u32_at(d, to + 0x0C)? as usize;
            let mut keys = Vec::with_capacity(key_count);
            if keys_rel != 0 && key_count > 0 {
                let times_off = to + keys_rel;
                let padded = key_count + (key_count & 1);
                let vals_off = times_off + padded * 2;
                if vals_off + key_count * 4 <= d.len() {
                    for k in 0..key_count {
                        let t = u16_at(d, times_off + k * 2)?;
                        let v = f32_at(d, vals_off + k * 4)?;
                        keys.push((t, v));
                    }
                }
            }
            tracks.push(EmpTrack {
                parameter,
                component,
                random_range,
                keys,
            });
        }
    }
    Ok(EmpAnimation { tracks })
}

fn parse_emp_texture(d: &[u8], tex_off: usize) -> Result<EmpTexture> {
    check(d, tex_off, 0x1C)?;
    let texture_index = u8_at(d, tex_off + 0x01)?;
    let flags = u8_at(d, tex_off + 0x02)?;
    let address_u = u8_at(d, tex_off + 0x04)?;
    let address_v = u8_at(d, tex_off + 0x05)?;
    let mirror_x = u8_at(d, tex_off + 0x08)?;
    let mirror_y = u8_at(d, tex_off + 0x09)?;
    let mode_raw = i16_at(d, tex_off + 0x0A)?;

    let mode = match mode_raw {
        1 => EmpTextureMode::Scroll {
            speed: [f32_at(d, tex_off + 0x0C)?, f32_at(d, tex_off + 0x10)?],
        },
        2 => {
            // EMP_TEXTURE_FRAMES starts at tex_off + 0x0C; count @ +0x0A, offset @ +0x0C (rel to EMP_TEXTURE_FRAMES).
            let frames_hdr = tex_off + 0x0C;
            let count = i16_at(d, frames_hdr + 0x0A)?.max(0) as usize;
            let frames_rel = u32_at(d, frames_hdr + 0x0C)? as usize;
            let mut frames = Vec::with_capacity(count);
            if frames_rel != 0 {
                let base = frames_hdr + frames_rel;
                for i in 0..count {
                    let fo = base + i * 0x14;
                    if fo + 0x14 > d.len() {
                        break;
                    }
                    frames.push(EmpTextureFrame {
                        duration: i16_at(d, fo)?,
                        rect: f32s_at::<4>(d, fo + 0x04)?,
                    });
                }
            }
            EmpTextureMode::Frames { frames }
        }
        _ => EmpTextureMode::Fixed {
            rect: f32s_at::<4>(d, tex_off + 0x0C)?,
        },
    };

    Ok(EmpTexture {
        texture_index,
        flags,
        address_u,
        address_v,
        mirror_x,
        mirror_y,
        mode,
    })
}

fn parse_emp_node(d: &[u8], o: usize, depth: usize) -> Result<EmpNode> {
    check(d, o, 0xA0)?;
    let name = fixed_str_at(d, o, 0x20)?;
    let node_flags = u32_at(d, o + 0x20)?;
    let node_type = u16_at(d, o + 0x24)?;
    let start_delay = i16_at(d, o + 0x26)?;
    let life = i16_at(d, o + 0x28)?;
    let life_random = i16_at(d, o + 0x2A)?;
    let interval = u8_at(d, o + 0x2E)?;
    let interval_random = u8_at(d, o + 0x2F)?;
    let amount = i16_at(d, o + 0x34)?;
    let amount_random = i16_at(d, o + 0x36)?;

    let position = f32s_at::<3>(d, o + 0x40)?;
    let position_range = f32s_at::<3>(d, o + 0x50)?;
    let rotation = f32s_at::<3>(d, o + 0x60)?;
    let rotation_range = f32s_at::<3>(d, o + 0x70)?;

    let animation = parse_emp_animation(d, o + 0x88)?;
    let anim_count = i16_at(d, o + 0x90)?.max(0) as usize;
    let child_count = i16_at(d, o + 0x92)?.max(0) as usize;
    let anims_rel = u32_at(d, o + 0x94)? as usize;
    let child_rel = u32_at(d, o + 0x9C)? as usize;

    let mut extra_animations = Vec::with_capacity(anim_count);
    if anims_rel != 0 {
        for i in 0..anim_count {
            extra_animations.push(parse_emp_animation(d, o + anims_rel + i * 8)?);
        }
    }

    let mut emit_params = [(0.0, 0.0); 3];
    let mut batch_order = 0u32;
    let mut material_index = -1i16;
    let mut textures = Vec::new();
    let mut size = [1.0; 3];
    let mut size_range = [0.0; 3];
    let mut color = [1.0; 4];
    let mut color_range = [0.0; 4];
    let mut color2 = [1.0; 4];
    let mut angle = 0.0;
    let mut angle_range = 0.0;
    let mut angle_speed = 0.0;
    let mut angle_speed_range = 0.0;
    let mut axis = [0.0, 0.0, 1.0];
    let mut segment_count = 0i16;

    if (node_type & 0xF00) == 0x100 && o + 0xB8 <= d.len() {
        for (i, slot) in emit_params.iter_mut().enumerate() {
            *slot = (f32_at(d, o + 0xA0 + i * 8)?, f32_at(d, o + 0xA4 + i * 8)?);
        }
    } else if (node_type & 0x200) != 0 && o + 0x120 <= d.len() {
        batch_order = u32_at(d, o + 0xA0)?;
        material_index = i16_at(d, o + 0xB0)?;
        let tex_count = i16_at(d, o + 0xB2)?.max(0) as usize;
        let tex_table_rel = u32_at(d, o + 0xB4)? as usize;
        if tex_table_rel != 0 && o + tex_table_rel + tex_count * 4 <= d.len() {
            for t in 0..tex_count {
                let tr = u32_at(d, o + tex_table_rel + t * 4)? as usize;
                if tr != 0
                    && o + tr + 0x1C <= d.len()
                    && let Ok(tex) = parse_emp_texture(d, o + tr)
                {
                    textures.push(tex);
                }
            }
        }
        let sx = f32_at(d, o + 0xB8)?;
        let sx_r = f32_at(d, o + 0xBC)?;
        let sz = f32_at(d, o + 0xC0)?;
        let sz_r = f32_at(d, o + 0xC4)?;
        let sy = f32_at(d, o + 0xC8)?;
        let sy_r = f32_at(d, o + 0xCC)?;
        size = if (node_flags & emp_node_flag::SIZES) != 0 {
            [sx, sy, sz]
        } else {
            [sx, sx, sx]
        };
        size_range = if (node_flags & emp_node_flag::SIZE_RANGES) != 0 {
            [sx_r, sy_r, sz_r]
        } else {
            [sx_r, sx_r, sx_r]
        };
        color = f32s_at::<4>(d, o + 0xD0)?;
        color_range = f32s_at::<4>(d, o + 0xE0)?;
        color2 = if (node_flags & emp_node_flag::COLOR2) != 0 {
            f32s_at::<4>(d, o + 0xF0)?
        } else {
            color
        };
        angle = f32_at(d, o + 0x110)?;
        angle_range = f32_at(d, o + 0x114)?;
        angle_speed = f32_at(d, o + 0x118)?;
        angle_speed_range = f32_at(d, o + 0x11C)?;
        if o + 0x12C <= d.len() {
            if node_type == emp_node_type::CONE {
                segment_count = i16_at(d, o + 0x120)?;
            } else {
                axis = f32s_at::<3>(d, o + 0x120)?;
            }
        }
    }

    let mut children = Vec::with_capacity(child_count);
    if child_rel != 0 && child_count > 0 {
        parse_emp_siblings(d, o + child_rel, depth + 1, &mut children)?;
    }

    Ok(EmpNode {
        name,
        node_flags,
        node_type,
        start_delay,
        life,
        life_random,
        interval,
        interval_random,
        amount,
        amount_random,
        position,
        position_range,
        rotation,
        rotation_range,
        animation,
        extra_animations,
        emit_params,
        batch_order,
        material_index,
        textures,
        size,
        size_range,
        color,
        color_range,
        color2,
        angle,
        angle_range,
        angle_speed,
        angle_speed_range,
        axis,
        segment_count,
        children,
    })
}

// ============================================================================
// #ETR — Trace / Ribbon Trail (`.etr` inside `.tbind.emb`)
// ============================================================================

pub mod etr_flag {
    pub const CAMERA_FACING: u32 = 0x0000_0001;
    pub const SHARED_COLOR: u32 = 0x0000_0004;
    pub const SPAWN_BY_DISTANCE: u32 = 0x0000_0008;
    pub const FADE_TOGETHER: u32 = 0x0000_0010;
    pub const HOLD_AGE: u32 = 0x0000_0100;
    pub const HOLD_UV: u32 = 0x0000_0200;
    pub const STOP_UV: u32 = 0x0001_0000;
    pub const UV_PER_NODE: u32 = 0x0002_0000;
    pub const UV_AROUND: u32 = 0x0004_0000;
    pub const HIDDEN: u32 = 0x2000_0000;
}

#[derive(Debug, Clone)]
pub struct EtrTrack {
    pub clock: u8,
    pub row: u8,
    pub component: u8,
    pub linear: bool,
    pub keys: Vec<(i16, f32)>,
}

impl EtrTrack {
    pub fn sample(&self, t: f32) -> Option<f32> {
        if self.keys.is_empty() {
            return None;
        }
        if self.keys.len() == 1 || t <= self.keys[0].0 as f32 {
            return Some(self.keys[0].1);
        }
        let last = self.keys[self.keys.len() - 1];
        if t >= last.0 as f32 {
            return Some(last.1);
        }
        for pair in self.keys.windows(2) {
            let (t0, v0) = (pair[0].0 as f32, pair[0].1);
            let (t1, v1) = (pair[1].0 as f32, pair[1].1);
            if t <= t1 {
                if !self.linear || t1 <= t0 {
                    return Some(v0);
                }
                let f = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
                return Some(v0 + (v1 - v0) * f);
            }
        }
        Some(last.1)
    }
}

#[derive(Debug, Clone, Default)]
pub struct EtrAnimation {
    pub anim_type: u8,
    pub flags: u8,
    pub tracks: Vec<EtrTrack>,
}

#[derive(Debug, Clone, Copy)]
pub struct EtrUvKey {
    pub frame: i32,
    pub rect: [f32; 4],
}

#[derive(Debug, Clone)]
pub enum EtrTextureMode {
    Fixed { rect: [f32; 4] },
    Scroll { speed: [f32; 2] },
    Sequence { length: i32, keys: Vec<EtrUvKey> },
}

#[derive(Debug, Clone)]
pub struct EtrTexture {
    pub texture_index: u8,
    pub address: u8,
    pub filter: u8,
    pub mode: EtrTextureMode,
}

#[derive(Debug, Clone)]
pub struct EtrEmitter {
    pub node_name: String,
    pub mirror_node_name: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub inversion: u8,
    pub divisions: i8,
    pub start: i16,
    pub interval: i16,
    pub duration: i16,
    pub flags: u32,
    pub shape: i32,
    pub camera_offset: f32,
    pub material_index: i16,
    pub textures: Vec<EtrTexture>,
    pub colors: [[f32; 4]; 2],
    pub width: f32,
    pub sides: i16,
    pub life: i16,
    pub animation: EtrAnimation,
    pub elements: Vec<EtrAnimation>,
}

#[derive(Debug, Clone, Default)]
pub struct EtrFile {
    pub emitters: Vec<EtrEmitter>,
}

impl EtrFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#ETR")?;
        let count = i16_at(d, 0x0C)?.max(0) as usize;
        let emitters_off = u32_at(d, 0x10)? as usize;
        let mut emitters = Vec::with_capacity(count);
        if emitters_off != 0 {
            for i in 0..count {
                let eo = emitters_off + i * 0xB0;
                if eo + 0xB0 > d.len() {
                    break;
                }
                emitters.push(parse_etr_emitter(d, eo)?);
            }
        }
        Ok(Self { emitters })
    }
}

fn parse_etr_animation(d: &[u8], off: usize) -> Result<EtrAnimation> {
    if off + 8 > d.len() {
        return Ok(EtrAnimation::default());
    }
    let anim_type = u8_at(d, off)?;
    let flags = u8_at(d, off + 1)?;
    let track_count = i16_at(d, off + 2)?.max(0) as usize;
    let tracks_rel = u32_at(d, off + 4)? as usize;
    let mut tracks = Vec::with_capacity(track_count);
    if tracks_rel != 0 {
        let base = off + tracks_rel;
        for i in 0..track_count {
            let to = base + i * 0x10;
            if to + 0x10 > d.len() {
                break;
            }
            let clock = u8_at(d, to)?;
            let row = u8_at(d, to + 1)?;
            let comp_raw = u16_at(d, to + 2)?;
            let component = (comp_raw & 0x0F) as u8;
            let linear = (comp_raw & 0xF0) == 0x10;
            let key_count = u16_at(d, to + 6)? as usize;
            let times_rel = u32_at(d, to + 8)? as usize;
            let vals_rel = u32_at(d, to + 0x0C)? as usize;
            let mut keys = Vec::with_capacity(key_count);
            if times_rel != 0 && vals_rel != 0 {
                let tbase = to + times_rel;
                let vbase = to + vals_rel;
                if tbase + key_count * 2 <= d.len() && vbase + key_count * 4 <= d.len() {
                    for k in 0..key_count {
                        keys.push((i16_at(d, tbase + k * 2)?, f32_at(d, vbase + k * 4)?));
                    }
                }
            }
            tracks.push(EtrTrack {
                clock,
                row,
                component,
                linear,
                keys,
            });
        }
    }
    Ok(EtrAnimation {
        anim_type,
        flags,
        tracks,
    })
}

fn parse_etr_texture(d: &[u8], o: usize) -> Result<EtrTexture> {
    check(d, o, 0x1C)?;
    let texture_index = u8_at(d, o + 1)?;
    let address = u8_at(d, o + 2)?;
    let filter = u8_at(d, o + 3)?;
    let uv_mode = i16_at(d, o + 0x0A)?;
    let mode = match uv_mode {
        1 => EtrTextureMode::Scroll {
            speed: [f32_at(d, o + 0x0C)?, f32_at(d, o + 0x10)?],
        },
        2 => {
            let seq = o + 0x0C;
            let length = i32_at(d, seq)?;
            let key_count = i16_at(d, seq + 0x0A)?.max(0) as usize;
            let keys_rel = u32_at(d, seq + 0x0C)? as usize;
            let mut keys = Vec::with_capacity(key_count);
            if keys_rel != 0 {
                let base = seq + keys_rel;
                for i in 0..key_count {
                    let ko = base + i * 0x14;
                    if ko + 0x14 > d.len() {
                        break;
                    }
                    keys.push(EtrUvKey {
                        frame: i32_at(d, ko)?,
                        rect: f32s_at::<4>(d, ko + 4)?,
                    });
                }
            }
            EtrTextureMode::Sequence { length, keys }
        }
        _ => EtrTextureMode::Fixed {
            rect: f32s_at::<4>(d, o + 0x0C)?,
        },
    };
    Ok(EtrTexture {
        texture_index,
        address,
        filter,
        mode,
    })
}

fn parse_etr_emitter(d: &[u8], eo: usize) -> Result<EtrEmitter> {
    let node_name = fixed_str_at(d, eo, 0x20)?;
    let mirror_node_name = fixed_str_at(d, eo + 0x20, 0x20)?;
    let position = f32s_at::<3>(d, eo + 0x40)?;
    let rotation = f32s_at::<3>(d, eo + 0x4C)?;
    let inversion = u8_at(d, eo + 0x58)?;
    let divisions = u8_at(d, eo + 0x59)? as i8;
    let start = i16_at(d, eo + 0x5A)?;
    let interval = i16_at(d, eo + 0x5C)?;
    let duration = i16_at(d, eo + 0x5E)?;
    let flags = u32_at(d, eo + 0x60)?;
    let shape = i32_at(d, eo + 0x64)?;
    let camera_offset = f32_at(d, eo + 0x68)?;
    let material_index = i16_at(d, eo + 0x6C)?;
    let tex_count = i16_at(d, eo + 0x6E)?.max(0) as usize;
    let tex_rel = u32_at(d, eo + 0x70)? as usize;

    let mut textures = Vec::with_capacity(tex_count);
    if tex_rel != 0 && eo + tex_rel + tex_count * 4 <= d.len() {
        for i in 0..tex_count {
            let tr = u32_at(d, eo + tex_rel + i * 4)? as usize;
            if tr != 0
                && eo + tr + 0x1C <= d.len()
                && let Ok(tex) = parse_etr_texture(d, eo + tr)
            {
                textures.push(tex);
            }
        }
    }

    let np = eo + 0x78;
    let colors = [f32s_at::<4>(d, np)?, f32s_at::<4>(d, np + 0x10)?];
    let width = f32_at(d, np + 0x20)?;
    let sides = i16_at(d, np + 0x24)?;
    let life = i16_at(d, np + 0x28)?;
    let elem_count = i16_at(d, np + 0x2A)?.max(0) as usize;
    let elem_rel = u32_at(d, np + 0x2C)? as usize;
    let animation = parse_etr_animation(d, np + 0x30)?;

    let mut elements = Vec::with_capacity(elem_count);
    if elem_rel != 0 {
        for i in 0..elem_count {
            elements.push(parse_etr_animation(d, np + elem_rel + i * 8)?);
        }
    }

    Ok(EtrEmitter {
        node_name,
        mirror_node_name,
        position,
        rotation,
        inversion,
        divisions,
        start,
        interval,
        duration,
        flags,
        shape,
        camera_offset,
        material_index,
        textures,
        colors,
        width,
        sides,
        life,
        animation,
        elements,
    })
}

// ============================================================================
// #ECF — Color Fade (`.ecf` inside `.cbind.emb`)
// ============================================================================

#[derive(Debug, Clone)]
pub struct EcfEntry {
    pub diffuse: [f32; 4],
    pub specular: [f32; 4],
    pub ambient: [f32; 4],
    pub material_name: String,
}

#[derive(Debug, Clone, Default)]
pub struct EcfFile {
    pub duration: u16,
    pub entries: Vec<EcfEntry>,
}

impl EcfFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#ECF")?;
        let duration = u16_at(d, 0x0C)?;
        let count = u16_at(d, 0x1A)? as usize;
        let off = u32_at(d, 0x1C)? as usize;
        let mut entries = Vec::with_capacity(count);
        if off != 0 {
            for i in 0..count {
                let eo = off + i * 0x64;
                if eo + 0x64 > d.len() {
                    break;
                }
                let diffuse = f32s_at::<4>(d, eo)?;
                let specular = f32s_at::<4>(d, eo + 0x10)?;
                let ambient = f32s_at::<4>(d, eo + 0x20)?;
                let name_rel = u32_at(d, eo + 0x54)? as usize;
                let material_name = if name_rel != 0 && eo + name_rel < d.len() {
                    cstr_at(d, eo + name_rel)?
                } else {
                    String::new()
                };
                entries.push(EcfEntry {
                    diffuse,
                    specular,
                    ambient,
                    material_name,
                });
            }
        }
        Ok(Self { duration, entries })
    }
}

// ============================================================================
// VfxPackage — Complete decoded `.eepk` + sibling containers
// ============================================================================

/// Fully decoded VFX package ready for GPU upload (both Native and WASM).
#[derive(Debug, Clone)]
pub struct VfxPackage {
    pub name: String,
    pub eepk: EepkFile,
    pub particles: Vec<Option<EmpFile>>,
    pub particle_materials: Vec<Option<EmmMaterial>>,
    pub particle_textures: Vec<Option<RgbaImage>>,
    pub traces: Vec<Option<EtrFile>>,
    pub trace_materials: Vec<Option<EmmMaterial>>,
    pub trace_textures: Vec<Option<RgbaImage>>,
    pub color_fades: Vec<Option<EcfFile>>,
    pub warnings: Vec<String>,
}

/// Companion file paths required to assemble a [`VfxPackage`] from a parsed [`EepkFile`].
#[derive(Debug, Clone, Default)]
pub struct VfxPackagePaths {
    pub pbind: Option<String>,
    pub ptcl_emm: Option<String>,
    pub ptcl_emb: Option<String>,
    pub tbind: Option<String>,
    pub trc_emm: Option<String>,
    pub trc_emb: Option<String>,
    pub cbind: Option<String>,
}

impl VfxPackagePaths {
    pub fn from_eepk(eepk: &EepkFile, eepk_cpk_path: &str) -> Self {
        let dir = eepk_cpk_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let join = |file: &Option<String>| -> Option<String> {
            let f = file.as_ref()?;
            if f.is_empty() || f == "NULL" {
                return None;
            }
            if dir.is_empty() {
                Some(f.clone())
            } else {
                Some(format!("{dir}/{f}"))
            }
        };

        let mut out = Self::default();
        if let Some(c) = eepk.container(EepkAssetKind::Particle) {
            out.pbind = join(&c.collection_file);
            out.ptcl_emm = join(&c.material_file);
            out.ptcl_emb = join(&c.texture_file);
        }
        if let Some(c) = eepk.container(EepkAssetKind::Trace) {
            out.tbind = join(&c.collection_file);
            out.trc_emm = join(&c.material_file);
            out.trc_emb = join(&c.texture_file);
        }
        if let Some(c) = eepk.container(EepkAssetKind::ColorFade) {
            out.cbind = join(&c.collection_file);
        }
        out
    }

    /// All non-empty companion CPK paths.
    pub fn all_paths(&self) -> Vec<&str> {
        [
            self.pbind.as_deref(),
            self.ptcl_emm.as_deref(),
            self.ptcl_emb.as_deref(),
            self.tbind.as_deref(),
            self.trc_emm.as_deref(),
            self.trc_emb.as_deref(),
            self.cbind.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// Raw companion byte blobs read from CPK / web `File.slice()`.
#[derive(Debug, Default)]
pub struct VfxPackageBlobs {
    pub pbind: Option<Vec<u8>>,
    pub ptcl_emm: Option<Vec<u8>>,
    pub ptcl_emb: Option<Vec<u8>>,
    pub tbind: Option<Vec<u8>>,
    pub trc_emm: Option<Vec<u8>>,
    pub trc_emb: Option<Vec<u8>>,
    pub cbind: Option<Vec<u8>>,
}

impl VfxPackage {
    /// Decodes a complete [`VfxPackage`] from its parsed [`EepkFile`] and companion blobs.
    pub fn from_blobs(name: impl Into<String>, eepk: EepkFile, blobs: &VfxPackageBlobs) -> Self {
        let name = name.into();
        let mut warnings = Vec::new();

        let particles = decode_emb_assets(
            blobs.pbind.as_deref(),
            "pbind",
            &mut warnings,
            EmpFile::parse,
        );
        let particle_materials = decode_emm(blobs.ptcl_emm.as_deref(), "ptcl.emm", &mut warnings);
        let particle_textures =
            decode_emb_textures(blobs.ptcl_emb.as_deref(), "ptcl.emb", &mut warnings);

        let traces = decode_emb_assets(
            blobs.tbind.as_deref(),
            "tbind",
            &mut warnings,
            EtrFile::parse,
        );
        let trace_materials = decode_emm(blobs.trc_emm.as_deref(), "trc.emm", &mut warnings);
        let trace_textures =
            decode_emb_textures(blobs.trc_emb.as_deref(), "trc.emb", &mut warnings);

        let color_fades = decode_emb_assets(
            blobs.cbind.as_deref(),
            "cbind",
            &mut warnings,
            EcfFile::parse,
        );

        Self {
            name,
            eepk,
            particles,
            particle_materials,
            particle_textures,
            traces,
            trace_materials,
            trace_textures,
            color_fades,
            warnings,
        }
    }
}

fn decode_emm(
    bytes: Option<&[u8]>,
    label: &str,
    warnings: &mut Vec<String>,
) -> Vec<Option<EmmMaterial>> {
    let Some(raw) = bytes else {
        return Vec::new();
    };
    match Emm::parse_indexed(raw) {
        Ok(m) => m,
        Err(e) => {
            warnings.push(format!("{label}: {e}"));
            Vec::new()
        }
    }
}

fn decode_emb_assets<T, F>(
    bytes: Option<&[u8]>,
    label: &str,
    warnings: &mut Vec<String>,
    parse: F,
) -> Vec<Option<T>>
where
    F: Fn(&[u8]) -> Result<T>,
{
    let Some(raw) = bytes else {
        return Vec::new();
    };
    let emb = match Emb::parse(raw) {
        Ok(e) => e,
        Err(e) => {
            warnings.push(format!("{label}: {e}"));
            return Vec::new();
        }
    };
    emb.entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            if entry.data.is_empty() {
                return None;
            }
            match parse(&entry.data) {
                Ok(v) => Some(v),
                Err(e) => {
                    warnings.push(format!("{label}[{i}]: {e}"));
                    None
                }
            }
        })
        .collect()
}

fn decode_emb_textures(
    bytes: Option<&[u8]>,
    label: &str,
    warnings: &mut Vec<String>,
) -> Vec<Option<RgbaImage>> {
    let Some(raw) = bytes else {
        return Vec::new();
    };
    let emb = match Emb::parse(raw) {
        Ok(e) => e,
        Err(e) => {
            warnings.push(format!("{label}: {e}"));
            return Vec::new();
        }
    };
    emb.entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            if entry.data.is_empty() {
                return None;
            }
            match decode_dds(&entry.data) {
                Ok(img) => Some(img),
                Err(e) => {
                    warnings.push(format!("{label}[{i}]: {e}"));
                    None
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emp_track_interpolation() {
        let track = EmpTrack {
            parameter: 2,
            component: 0,
            random_range: 0.0,
            keys: vec![(0, 1.0), (50, 3.0), (100, 0.0)],
        };
        assert_eq!(track.sample(-5.0), Some(1.0));
        assert!((track.sample(25.0).unwrap() - 2.0).abs() < 1e-5);
        assert!((track.sample(75.0).unwrap() - 1.5).abs() < 1e-5);
        assert_eq!(track.sample(120.0), Some(0.0));
    }

    #[test]
    fn parse_synthetic_ers_and_aur() {
        // Minimal #ERS: 1 group (id=0) with 1 entry (id=6, name="BTL_CMN", path="cmn/BTL_CMN.eepk")
        let mut ers = vec![0u8; 0x60];
        ers[0..4].copy_from_slice(b"#ERS");
        ers[0x0C..0x0E].copy_from_slice(&1u16.to_le_bytes());
        ers[0x14..0x18].copy_from_slice(&0x18u32.to_le_bytes());
        // Group table at 0x18 -> group at 0x20
        ers[0x18..0x1C].copy_from_slice(&0x20u32.to_le_bytes());
        // SpecGroup at 0x20: group_id=0, entry_count=1, entries_off=0x10
        ers[0x2A..0x2C].copy_from_slice(&1u16.to_le_bytes());
        ers[0x2C..0x30].copy_from_slice(&0x10u32.to_le_bytes());
        // Entry offset table at 0x30 -> rel 0x14 (0x34)
        ers[0x30..0x34].copy_from_slice(&0x14u32.to_le_bytes());
        // SpecEntry at 0x34: id=6, name="BTL_CMN", path_off=0x10 (0x44)
        ers[0x34..0x36].copy_from_slice(&6u16.to_le_bytes());
        ers[0x38..0x3F].copy_from_slice(b"BTL_CMN");
        ers[0x40..0x44].copy_from_slice(&0x10u32.to_le_bytes());
        let p = b"cmn/BTL_CMN.eepk\0";
        ers[0x44..0x44 + p.len()].copy_from_slice(p);

        let parsed = ErsFile::parse(&ers).expect("ERS parse");
        let entry = parsed.find(0, 6).expect("find (0,6)");
        assert_eq!(entry.name, "BTL_CMN");
        assert_eq!(entry.cpk_path(), "data/vfx/cmn/BTL_CMN.eepk");

        // Minimal #AUR: 1 aura (id=0, slot 1 -> 31), 1 chara (chara_id=10, costume=0 -> aura 0)
        let mut aur = vec![0u8; 0x50];
        aur[0..4].copy_from_slice(b"#AUR");
        aur[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
        aur[0x0C..0x10].copy_from_slice(&0x20u32.to_le_bytes());
        aur[0x18..0x1C].copy_from_slice(&1u32.to_le_bytes());
        aur[0x1C..0x20].copy_from_slice(&0x38u32.to_le_bytes());
        // AuraEntry at 0x20: id=0, unk=0, slot_count=1, slots_off=0x30
        aur[0x28..0x2C].copy_from_slice(&1u32.to_le_bytes());
        aur[0x2C..0x30].copy_from_slice(&0x30u32.to_le_bytes());
        // Slot at 0x30: (1, 31)
        aur[0x30..0x34].copy_from_slice(&1u32.to_le_bytes());
        aur[0x34..0x38].copy_from_slice(&31i32.to_le_bytes());
        // CharaAuraEntry at 0x38: chara=10, costume=0, aura=0, glare=0
        aur[0x38..0x3C].copy_from_slice(&10u32.to_le_bytes());

        let parsed_aur = AurFile::parse(&aur).expect("AUR parse");
        assert_eq!(parsed_aur.aura_id_for_chara(10, 0), 0);
        assert_eq!(parsed_aur.aura(0).unwrap().effect_id(1), Some(31));
    }

    #[test]
    fn parse_synthetic_eepk() {
        let mut buf = vec![0u8; 0x100];
        buf[0..4].copy_from_slice(b"#EPK");
        buf[0x0C..0x0E].copy_from_slice(&1u16.to_le_bytes()); // 1 container
        buf[0x0E..0x10].copy_from_slice(&1u16.to_le_bytes()); // 1 effect
        buf[0x10..0x14].copy_from_slice(&0x20u32.to_le_bytes()); // container @ 0x20
        buf[0x14..0x18].copy_from_slice(&0x50u32.to_le_bytes()); // effect table @ 0x50

        // Container @ 0x20 (0x30 bytes): kind = 1 (Particle), pbind @ +0x38 (0x58)
        buf[0x30] = 1;
        buf[0x44..0x48].copy_from_slice(&0x38u32.to_le_bytes());
        buf[0x50..0x54].copy_from_slice(&0x70u32.to_le_bytes()); // effect[0] @ 0x70
        let fname = b"TEST.pbind.emb\0";
        buf[0x58..0x58 + fname.len()].copy_from_slice(fname);

        // EffectEntry @ 0x70: effect_id = 42, spawn_count = 1, spawns_rel = 0x10 (0x80)
        buf[0x70..0x74].copy_from_slice(&42u32.to_le_bytes());
        buf[0x7A..0x7C].copy_from_slice(&1u16.to_le_bytes());
        buf[0x7C..0x80].copy_from_slice(&0x10u32.to_le_bytes());
        // SpawnEntry @ 0x80 (0x64 bytes): asset_index = 7, asset_kind = 1
        buf[0x80..0x82].copy_from_slice(&7u16.to_le_bytes());
        buf[0x82] = 1;
        buf[0x80 + 0x4C..0x80 + 0x50].copy_from_slice(&1.5f32.to_le_bytes());

        let epk = EepkFile::parse(&buf).expect("EPK parse");
        assert_eq!(epk.containers.len(), 1);
        assert_eq!(
            epk.containers[0].collection_file.as_deref(),
            Some("TEST.pbind.emb")
        );
        let eff = epk.effect(42).expect("effect 42");
        assert_eq!(eff.spawns.len(), 1);
        assert_eq!(eff.spawns[0].asset_index, 7);
        assert_eq!(eff.spawns[0].asset_kind, EepkAssetKind::Particle);
        assert!((eff.spawns[0].scale_min - 1.5).abs() < 1e-6);
    }
}
