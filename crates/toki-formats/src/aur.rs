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

/// The preset of a transformation of this kind (`Mob +0x22ec`), read from
/// `DBXV2.exe` (0x1401038e0). `None` where the fighter keeps its own.
pub fn form_aura(kind: i16) -> Option<u32> {
    Some(match kind {
        0x00 => 5,
        0x01 => 6,
        0x02 => 7,
        0x03 | 0x0a => 15,
        0x04..=0x06 => 13,
        0x07 => 14,
        0x08 => 18,
        0x09 => 19,
        0x0b => 24,
        0x0c => 25,
        0x0d => 20,
        0x0f | 0x11 | 0x12 => 22,
        0x10 => 23,
        0x13 => 30,
        0x14 | 0x15 => 33,
        0x18 => 21,
        0x19 => 39,
        0x1a => 48,
        0x1b => 52,
        0x1c => 53,
        0x1d => 55,
        0x1e => 36,
        0x1f => 56,
        0x20 => 58,
        0x21 => 59,
        0x22 => 60,
        0x26 => 66,
        0x27 => 67,
        0x28 | 0x29 => 70,
        0x2a => 71,
        _ => return None,
    })
}

/// The screen effect (`data/pe/cmn.bpe`) that puts a glowing outline around the fighter while a
/// transformation shows this preset, read from `DBXV2.exe` (0x140103ca0). There is none while the
/// fighter boosts.
pub fn aura_screen_effect(preset: u32) -> Option<usize> {
    Some(match preset {
        26 | 27 | 29 | 31 | 50 => 0x53,
        36 => 0x101,
        39 => 0x104,
        45 => 0x109,
        46 => 0x111,
        51 => 0x118,
        52 => 0x119,
        53 => 0x12E,
        57..=60 | 65 | 66 | 69 | 71 => 0x140,
        61 => 0x154,
        63 | 67 | 68 | 70 => 0x172,
        64 => 0x173,
        _ => return None,
    })
}

/// Character-to-aura assignment (`chara_id` matches `CMS` character ID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AurChara {
    pub chara_id: u32,
    pub costume: u32,
    pub aura_id: u32,
    /// The fighter has its aura from the start, as one that is transformed all the time
    /// (0x140102720).
    pub is_lasting: bool,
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
                is_lasting: u32_at(d, o + 12)? & 1 != 0,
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

    /// Whether this costume shows its aura all the time. Costume 0 does not stand in here.
    pub fn has_lasting_aura(&self, chara_id: u32, costume: u32) -> bool {
        self.charas
            .iter()
            .any(|c| c.chara_id == chara_id && c.costume == costume && c.is_lasting)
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
                is_lasting: true,
            }],
        };
        assert_eq!(aur.aura_id_for_chara(0, 5), Some(3));
        assert_eq!(
            aur.aura(3).unwrap().effect_id(aura_type::BOOST_LOOP),
            Some(31)
        );
        assert_eq!(aur.aura_id_for_chara(99, 0), None);
        assert!(aur.has_lasting_aura(0, 0));
        assert!(!aur.has_lasting_aura(0, 5), "only the preset falls back");
    }
}
