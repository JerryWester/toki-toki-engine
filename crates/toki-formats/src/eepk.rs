//! `#EPK` (`.eepk` Effect Package) parser.
//!
//! Layout comes from `DBXV2/Game/Vfx/ResourceContainer.cpp` (`PoolFilePrefix`,
//! `PoolRecord`, `PoolElement`) and `DBXV2/Game/Vfx/Effect.h` / `Effect.cpp` /
//! `VfxUtil.h` (`SpawnEntry`, attachment/orientation/scale/fade/loop flags).

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#EPK";

/// Pool category in `PoolRecord::type` and `SpawnEntry::pool_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PoolKind {
    Object = 0,
    Particle = 1,
    Trace = 2,
    Light = 3,
    ColorFade = 4,
}

impl PoolKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Object),
            1 => Some(Self::Particle),
            2 => Some(Self::Trace),
            3 => Some(Self::Light),
            4 => Some(Self::ColorFade),
            _ => None,
        }
    }
}

/// `SpawnEntry::attach_type` (`VfxUtil.h`).
pub mod attach_type {
    pub const PLACE: u8 = 0;
    pub const BONE: u8 = 2;
    pub const CAMERA: u8 = 3;
}

/// `SpawnEntry::turn_mode` (`Effect.cpp`).
pub mod turn_mode {
    pub const NONE: u8 = 0;
    pub const DIRECTION: u8 = 1;
    pub const BONE: u8 = 2;
    pub const CAMERA: u8 = 3;
    pub const MOVEMENT: u8 = 4;
}

/// `SpawnEntry::flags20` (`VfxUtil.h` / `Effect.cpp`).
pub mod flags20 {
    pub const FOLLOW_POSITION: u32 = 0x01;
    pub const FOLLOW_ROTATION: u32 = 0x02;
    pub const UPDATE_MATRIX: u32 = 0x04;
    pub const ON_GROUND: u32 = 0x08;
    pub const OWNER_TIMESCALE: u32 = 0x10;
    pub const USE_OFFSET: u32 = 0x20;
    pub const RANDOM_ROTATION: u32 = 0x40;
    pub const IGNORE_PAUSE: u32 = 0x80;
}

/// `SpawnEntry::flags24` (`Effect.cpp` / `Object.cpp`).
pub mod flags24 {
    pub const LOOP: u32 = 0x0000_0001;
    pub const FADE_NEAR_FAR: u32 = 0x0001_0000;
    pub const NO_FRUSTUM_CULL: u32 = 0x0002_0000;
    /// An object that only pushes the grass around: it is drawn into the picture of
    /// `Common::GrassActionManager` instead of the scene (`Object::vf02`).
    pub const GRASS: u32 = 0x0004_0000;
    /// A new effect takes the largest scale of its owner (`ParticleContainer::vf00`).
    pub const SPAWN_OWNER_SCALE: u32 = 0x0010_0000;
    /// The same with the scale of the bone.
    pub const SPAWN_BONE_SCALE: u32 = 0x0020_0000;
    pub const OWNER_ROTATION: u32 = 0x0040_0000;
    /// An object that is a hole in the scene (`Object::Create`, `Common::DecalManager`).
    pub const CARVE: u32 = 0x0100_0000;
    /// An object lit by the fighters' light instead of the stage's (`Object::vf02`,
    /// `LightingInterface::assignLightCharaForVFX`), such as the dragon of Dragon Fist.
    pub const CHARA_LIGHT: u32 = 0x0200_0000;
    pub const OWNER_SCALES_BONE: u32 = 0x0800_0000;
    pub const OWNER_SCALE: u32 = 0x1000_0000;
    pub const BONE_SCALE: u32 = 0x2000_0000;
    pub const LOWER_BY_BONE: u32 = 0x4000_0000;
    pub const UPRIGHT_IN_OWNER: u32 = 0x8000_0000;
}

/// One named file attached to a [`PoolElement`] (`PoolElement::Kind`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolFileRef {
    /// `0` = `.emo`, `1` = `.emm`, `2` = `.emb`, `3` = `.ema`, `4` = `.emp`, `5` = `.etr`.
    pub kind: i8,
    pub name: String,
}

/// One resource slot inside a [`PoolRecord`] (`PoolElement`, 12 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolElement {
    /// Element index inside its pool (`0..element_count`).
    pub index: u16,
    /// Stored ID at `+0x00` of `PoolElement`.
    pub element_id: u16,
    pub files: Vec<PoolFileRef>,
}

/// One resource pool (`PoolRecord`, `0x30` bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolRecord {
    pub kind: PoolKind,
    pub pool_size: u32,
    pub elements: Vec<PoolElement>,
    /// Container `.emb` (`.pbind.emb`, `.tbind.emb`, `.cbind.emb`) when packed.
    pub collection_file: Option<String>,
    /// Shared `.emm` material file (`.ptcl.emm`, `.trc.emm`).
    pub material_file: Option<String>,
    /// Shared `.emb` texture archive (`.ptcl.emb`, `.trc.emb`).
    pub texture_file: Option<String>,
}

/// One spawn instruction inside an [`EepkEffect`] (`SpawnEntry`, `0x64` bytes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpawnEntry {
    /// Index into the pool selected by [`Self::pool_type`].
    pub resource_index: u16,
    /// Pool category (`0` Object, `1` Particle, `2` Trace, `3` Light, `4` ColorFade).
    pub pool_type: u8,
    /// [`attach_type`] (`0` place, `2` bone, `3` camera).
    pub attach_type: u8,
    /// [`turn_mode`] (`1` direction, `2` bone, `3` camera, `4` movement).
    pub turn_mode: u8,
    /// `Effect::vf04`: `1` = immediate release, `2` = stop/detach (`vf25`).
    pub release_mode: u8,
    /// Forward axis (`0` = +X, `1` = +Y, `2` = -Z).
    pub axis: u8,
    /// Camera-facing depth bias (`m_offset_scale`, `+0x18`).
    pub offset_scale: f32,
    /// Delay timer in frames (`m_timer`, `+0x1C`).
    pub delay_frames: i16,
    /// Motion ID for Object/Light effects (`m_motion_id`, `+0x1E`).
    pub motion_id: u16,
    /// [`flags20`].
    pub flags20: u32,
    /// [`flags24`].
    pub flags24: u32,
    /// Local offset (`m_scale28/2c/30`, `+0x28..0x34`).
    pub offset: [f32; 3],
    pub rot_x: [f32; 2],
    pub rot_y: [f32; 2],
    pub rot_z: [f32; 2],
    pub scale: [f32; 2],
    pub fade_near: f32,
    pub fade_far: f32,
    pub loop_start: i16,
    pub loop_end: i16,
    pub bone_name: Option<String>,
}

impl SpawnEntry {
    pub fn pool_kind(&self) -> Option<PoolKind> {
        PoolKind::from_u8(self.pool_type)
    }
}

/// One numbered effect entry in a `#EPK` file.
#[derive(Debug, Clone, PartialEq)]
pub struct EepkEffect {
    pub id: u32,
    /// Stands for one effect per kind of ground: the kind that is under it is added to the
    /// number (`Vfx::ManagerEntry::Dispatch`, stage packages only).
    pub by_ground: bool,
    pub spawns: Vec<SpawnEntry>,
}

/// Parsed `#EPK` (`.eepk`) file.
#[derive(Debug, Clone, PartialEq)]
pub struct EepkFile {
    pub pools: Vec<PoolRecord>,
    pub effects: Vec<Option<EepkEffect>>,
}

impl EepkFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x18 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x18,
                actual: d.len(),
            });
        }
        let record_count = u16_at(d, 0x0C)? as usize;
        let entry_count = u16_at(d, 0x0E)? as usize;
        let records_off = u32_at(d, 0x10)? as usize;
        let entry_offsets_off = u32_at(d, 0x14)? as usize;

        let mut pools = Vec::with_capacity(record_count);
        for ri in 0..record_count {
            let r_off = records_off + ri * 0x30;
            let pool_size = u32_at(d, r_off)?;
            let kind_raw = u8_at(d, r_off + 0x10)?;
            let Some(kind) = PoolKind::from_u8(kind_raw) else {
                continue;
            };
            let elem_count = u16_at(d, r_off + 0x1E)? as usize;
            let elems_rel = u32_at(d, r_off + 0x20)? as usize;
            let coll_rel = u32_at(d, r_off + 0x24)? as usize;
            let mat_rel = u32_at(d, r_off + 0x28)? as usize;
            let tex_rel = u32_at(d, r_off + 0x2C)? as usize;

            let mut elements = Vec::with_capacity(elem_count);
            if elems_rel != 0 {
                for ei in 0..elem_count {
                    let e_off = r_off + elems_rel + ei * 12;
                    let element_id = u16_at(d, e_off)?;
                    let name_count = u8_at(d, e_off + 3)? as usize;
                    let kinds_rel = u32_at(d, e_off + 4)? as usize;
                    let names_rel = u32_at(d, e_off + 8)? as usize;
                    let mut files = Vec::with_capacity(name_count);
                    for j in 0..name_count {
                        let fk = if kinds_rel != 0 {
                            u8_at(d, e_off + kinds_rel + j)? as i8
                        } else {
                            -1
                        };
                        let name = if names_rel != 0 {
                            let n_rel = u32_at(d, e_off + names_rel + j * 4)? as usize;
                            if n_rel != 0 {
                                cstr_at(d, e_off + n_rel)?
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        };
                        if !name.is_empty() {
                            files.push(PoolFileRef { kind: fk, name });
                        }
                    }
                    elements.push(PoolElement {
                        index: ei as u16,
                        element_id,
                        files,
                    });
                }
            }

            let opt_str = |rel: usize| -> Result<Option<String>> {
                if rel == 0 {
                    Ok(None)
                } else {
                    Ok(Some(cstr_at(d, r_off + rel)?))
                }
            };

            pools.push(PoolRecord {
                kind,
                pool_size,
                elements,
                collection_file: opt_str(coll_rel)?,
                material_file: opt_str(mat_rel)?,
                texture_file: opt_str(tex_rel)?,
            });
        }

        let mut effects = Vec::with_capacity(entry_count);
        for ei in 0..entry_count {
            let e_off = u32_at(d, entry_offsets_off + ei * 4)? as usize;
            if e_off == 0 {
                effects.push(None);
                continue;
            }
            let id = u32::from(u16_at(d, e_off)?);
            let by_ground = (u16_at(d, e_off + 0x02)? & 1) != 0;
            let spawn_count = u16_at(d, e_off + 0x0A)? as usize;
            let spawn_rel = u32_at(d, e_off + 0x0C)? as usize;
            let mut spawns = Vec::with_capacity(spawn_count);
            if spawn_rel != 0 {
                for si in 0..spawn_count {
                    let s_off = e_off + spawn_rel + si * 0x64;
                    let bone_rel = u32_at(d, s_off + 0x60)? as usize;
                    let bone_name = if bone_rel != 0 {
                        let s = cstr_at(d, s_off + bone_rel)?;
                        (!s.is_empty()).then_some(s)
                    } else {
                        None
                    };
                    spawns.push(SpawnEntry {
                        resource_index: u16_at(d, s_off)?,
                        pool_type: u8_at(d, s_off + 0x02)?,
                        attach_type: u8_at(d, s_off + 0x03)?,
                        turn_mode: u8_at(d, s_off + 0x04)?,
                        release_mode: u8_at(d, s_off + 0x05)?,
                        axis: u8_at(d, s_off + 0x06)?,
                        offset_scale: f32_at(d, s_off + 0x18)?,
                        delay_frames: i16_at(d, s_off + 0x1C)?,
                        motion_id: u16_at(d, s_off + 0x1E)?,
                        flags20: u32_at(d, s_off + 0x20)?,
                        flags24: u32_at(d, s_off + 0x24)?,
                        offset: f32s_at(d, s_off + 0x28)?,
                        rot_x: [f32_at(d, s_off + 0x34)?, f32_at(d, s_off + 0x38)?],
                        rot_y: [f32_at(d, s_off + 0x3C)?, f32_at(d, s_off + 0x40)?],
                        rot_z: [f32_at(d, s_off + 0x44)?, f32_at(d, s_off + 0x48)?],
                        scale: [f32_at(d, s_off + 0x4C)?, f32_at(d, s_off + 0x50)?],
                        fade_near: f32_at(d, s_off + 0x54)?,
                        fade_far: f32_at(d, s_off + 0x58)?,
                        loop_start: i16_at(d, s_off + 0x5C)?,
                        loop_end: i16_at(d, s_off + 0x5E)?,
                        bone_name,
                    });
                }
            }
            effects.push(Some(EepkEffect {
                id,
                by_ground,
                spawns,
            }));
        }

        Ok(Self { pools, effects })
    }

    pub fn pool(&self, kind: PoolKind) -> Option<&PoolRecord> {
        self.pools.iter().find(|p| p.kind == kind)
    }

    pub fn effect(&self, id: usize) -> Option<&EepkEffect> {
        self.effects.get(id)?.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(EepkFile::parse(b"BAD!").is_err());
        assert!(EepkFile::parse(b"#EPK\x00\x00").is_err());
    }

    #[test]
    fn parses_empty_eepk_header() {
        let mut buf = vec![0u8; 0x20];
        buf[0..4].copy_from_slice(b"#EPK");
        let epk = EepkFile::parse(&buf).expect("empty EEPK");
        assert!(epk.pools.is_empty());
        assert!(epk.effects.is_empty());
    }

    #[test]
    fn reads_which_effects_go_by_the_ground() {
        let file = |flags: u16| {
            let mut buf = vec![0u8; 0x30];
            buf[0..4].copy_from_slice(b"#EPK");
            buf[0x0E] = 1; // one effect,
            buf[0x14] = 0x18; // the list of places,
            buf[0x18] = 0x20; // and its place
            buf[0x22..0x24].copy_from_slice(&flags.to_le_bytes());
            buf
        };
        let by_ground = |flags| {
            EepkFile::parse(&file(flags)).unwrap().effects[0]
                .as_ref()
                .unwrap()
                .by_ground
        };
        assert!(by_ground(1));
        assert!(!by_ground(2));
    }
}
