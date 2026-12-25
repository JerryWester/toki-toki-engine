//! `#AUR` (`data/system/aura_setting.aur`) fighter aura configuration parser.
//!
//! Maps `(character_cms_id, costume)` to an aura preset ID, and each aura
//! preset to `BTL_AURA.eepk` effect IDs across the 7 aura types
//! (`BoostStart`, `BoostLoop`, `BoostEnd`, `KiaiCharge`, `KiryokuMax`,
//! `HenshinStart`, `HenshinEnd`).

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#AUR";

/// Standard aura type indices in `data/system/aura_setting.aur`.
pub mod aura_type {
    pub const BOOST_START: usize = 0;
    pub const BOOST_LOOP: usize = 1;
    pub const BOOST_END: usize = 2;
    pub const KIAI_CHARGE: usize = 3;
    pub const KIRYOKU_MAX: usize = 4;
    pub const HENSHIN_START: usize = 5;
    pub const HENSHIN_END: usize = 6;
}

/// One effect binding inside an [`AurEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AurEffectRef {
    /// Aura type index (`0..7`, see [`aura_type`]).
    pub aura_type: u32,
    /// Effect ID in `BTL_AURA.eepk`, or negative (`-1`) for none.
    pub effect_id: i32,
}

/// One aura preset (e.g. base blue/white, Super Saiyan, SSB, Villainous).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AurEntry {
    pub id: u32,
    pub unk04: u32,
    pub effects: Vec<AurEffectRef>,
}

impl AurEntry {
    /// Returns the `BTL_AURA.eepk` effect ID for `aura_type`, if configured (`>= 0`).
    pub fn effect_id(&self, kind: usize) -> Option<u32> {
        self.effects
            .iter()
            .find(|e| e.aura_type as usize == kind)
            .and_then(|e| (e.effect_id >= 0).then_some(e.effect_id as u32))
    }
}

/// Character-to-aura assignment (`chara_id` matches `CMS` character ID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AurChara {
    pub chara_id: u32,
    pub costume: u32,
    pub aura_id: u32,
    pub glare: u32,
}

/// Parsed `#AUR` file (`data/system/aura_setting.aur`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AurFile {
    pub auras: Vec<AurEntry>,
    pub type_names: Vec<String>,
    pub charas: Vec<AurChara>,
}

impl AurFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x20 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x20,
                actual: d.len(),
            });
        }
        let aura_count = u32_at(d, 0x08)? as usize;
        let aura_off = u32_at(d, 0x0C)? as usize;
        let type_count = u32_at(d, 0x10)? as usize;
        let type_names_off = u32_at(d, 0x14)? as usize;
        let chara_count = u32_at(d, 0x18)? as usize;
        let chara_off = u32_at(d, 0x1C)? as usize;

        let mut auras = Vec::with_capacity(aura_count);
        for i in 0..aura_count {
            let o = aura_off + i * 16;
            let id = u32_at(d, o)?;
            let unk04 = u32_at(d, o + 4)?;
            let eff_count = u32_at(d, o + 8)? as usize;
            let eff_off = u32_at(d, o + 12)? as usize;
            let mut effects = Vec::with_capacity(eff_count);
            for j in 0..eff_count {
                let eo = eff_off + j * 8;
                effects.push(AurEffectRef {
                    aura_type: u32_at(d, eo)?,
                    effect_id: i32_at(d, eo + 4)?,
                });
            }
            auras.push(AurEntry { id, unk04, effects });
        }

        let mut type_names = Vec::with_capacity(type_count);
        for i in 0..type_count {
            let name_off = u32_at(d, type_names_off + i * 4)? as usize;
            type_names.push(if name_off != 0 {
                cstr_at(d, name_off)?
            } else {
                String::new()
            });
        }

        let mut charas = Vec::with_capacity(chara_count);
        for i in 0..chara_count {
            let o = chara_off + i * 16;
            charas.push(AurChara {
                chara_id: u32_at(d, o)?,
                costume: u32_at(d, o + 4)?,
                aura_id: u32_at(d, o + 8)?,
                glare: u32_at(d, o + 12)?,
            });
        }

        Ok(Self {
            auras,
            type_names,
            charas,
        })
    }

    /// Looks up the aura preset ID for `(chara_id, costume)`, falling back to costume 0.
    pub fn aura_id_for_chara(&self, chara_id: u32, costume: u32) -> Option<u32> {
        self.charas
            .iter()
            .find(|c| c.chara_id == chara_id && c.costume == costume)
            .or_else(|| {
                self.charas
                    .iter()
                    .find(|c| c.chara_id == chara_id && c.costume == 0)
            })
            .map(|c| c.aura_id)
    }

    /// Finds an aura entry by its preset `id`.
    pub fn aura(&self, aura_id: u32) -> Option<&AurEntry> {
        self.auras.iter().find(|a| a.id == aura_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(AurFile::parse(b"NOPE").is_err());
        assert!(AurFile::parse(b"#AUR\x00\x00").is_err());
    }

    #[test]
    fn costume_lookup_falls_back_to_costume_zero() {
        let aur = AurFile {
            auras: vec![AurEntry {
                id: 3,
                unk04: 0,
                effects: vec![AurEffectRef {
                    aura_type: aura_type::BOOST_LOOP as u32,
                    effect_id: 31,
                }],
            }],
            type_names: vec![],
            charas: vec![AurChara {
                chara_id: 0,
                costume: 0,
                aura_id: 3,
                glare: 0,
            }],
        };
        assert_eq!(aur.aura_id_for_chara(0, 5), Some(3));
        assert_eq!(
            aur.aura(3).unwrap().effect_id(aura_type::BOOST_LOOP),
            Some(31)
        );
        assert_eq!(aur.aura_id_for_chara(99, 0), None);
    }
}
