//! `#BCM` (Battle Command) binary command-tree parser.
//!
//! Layout, input button masks, direction flags, and hold modes match
//! `DBXV2/Game/Battle/Command.h`.

use crate::bin_util::*;
use crate::{FormatError, Result};

/// Size of one `#BCM` entry node in bytes (`static_assert(sizeof(BcmEntry) == 0x70)`).
pub const BCM_ENTRY_SIZE: usize = 0x70;

/// Button bitmask constants (`Command.h::BcmButtonBit`).
pub mod button_bits {
    pub const LIGHT: u32 = 0x0000_0001;
    pub const HEAVY: u32 = 0x0000_0002;
    pub const KIBLAST: u32 = 0x0000_0004;
    pub const JUMP: u32 = 0x0000_0008;
    pub const SKILL_MOD: u32 = 0x0000_0010;
    pub const BOOST: u32 = 0x0000_0020;
    pub const GUARD: u32 = 0x0000_0040;
    pub const SUPER1: u32 = 0x0000_0100;
    pub const SUPER2: u32 = 0x0000_0200;
    pub const SUPER3: u32 = 0x0000_0400;
    pub const SUPER4: u32 = 0x0000_0800;
    pub const ULT1: u32 = 0x0000_1000;
    pub const ULT2: u32 = 0x0000_2000;
    pub const AWOKEN: u32 = 0x0000_4000;
    pub const EVASIVE: u32 = 0x0000_8000;
    pub const ACTIVE_FACE: u32 = 0x0001_0000;
    pub const ACTIVE_SUPER: u32 = 0x0002_0000;
    pub const ACTIVE_ULT: u32 = 0x0004_0000;
    pub const SWITCH_TARGET: u32 = 0x0008_0000;
    pub const LOCK_ON: u32 = 0x0010_0000;
    pub const DESCEND: u32 = 0x0020_0000;
    pub const RADAR: u32 = 0x0040_0000;
    pub const ASCEND: u32 = 0x0080_0000;
    pub const ULT_MOD: u32 = 0x0100_0000;
    pub const CONSUMED_FRAME: u32 = 0x8000_0000;
}

/// Directional condition flags (`Command.h::BcmDirBit`).
pub mod dir_bits {
    pub const CHARA_FWD: u32 = 0x0001;
    pub const CHARA_BACK: u32 = 0x0002;
    pub const CHARA_LEFT: u32 = 0x0004;
    pub const CHARA_RIGHT: u32 = 0x0008;
    pub const FLICK: u32 = 0x0010;
    pub const CAM_UP: u32 = 0x0020;
    pub const CAM_DOWN: u32 = 0x0040;
    pub const CAM_LEFT: u32 = 0x0080;
    pub const CAM_RIGHT: u32 = 0x0100;
}

/// Trigger evaluation mode (`BcmEntry::hold_type`, `Command.h::BcmHoldType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BcmHoldType {
    /// `0` — Rising edge (supports multi-button tolerance window).
    PressEdge,
    /// `1` — Released now, held prev frame, `holdFrames >= hold_frames`.
    ReleaseAfter,
    /// `2` — Held now and `holdFrames >= hold_frames`.
    HeldDuration,
    /// `3` — Falling edge.
    ReleaseEdge,
    /// `4` — Only at ring head and button not held.
    NotHeldNow,
    Unknown(u16),
}

impl From<u16> for BcmHoldType {
    fn from(v: u16) -> Self {
        match v {
            0 => Self::PressEdge,
            1 => Self::ReleaseAfter,
            2 => Self::HeldDuration,
            3 => Self::ReleaseEdge,
            4 => Self::NotHeldNow,
            other => Self::Unknown(other),
        }
    }
}

/// Bits of [`BcmEntry::extra_flags`].
pub mod extra_flags {
    /// The skill has to have reached [`BcmEntry::level`](super::BcmEntry::level).
    pub const LEVEL: u8 = 0x01;
}

/// Single `0x70`-byte node in a `#BCM` command tree (`Command.h::BcmEntry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BcmEntry {
    pub index: usize,
    pub unk00: u32,
    /// `dir_bits::*` mask (`0` = any direction).
    pub dir_condition: u32,
    /// `button_bits::*` mask.
    pub button_mask: u32,
    pub hold_type: BcmHoldType,
    /// Loop mode (`2` = hold, `3` = tap, `5` = rapid-tap, `6` = dir+hold).
    pub loop_mode: u16,
    /// Matched against pass/state in `CanExecuteBcmEntry`.
    pub activator_state: u16,
    /// `+0x12`: only against targets of this
    /// [build](crate::camera::CharaModelSpec::build), 0 for any.
    pub target_build: u8,
    /// `+0x13`: the level that its skill needs, if [`extra_flags::LEVEL`] is set.
    pub level: u8,
    /// Required hold duration in 60fps frames.
    pub hold_frames: i16,
    pub max_loop_frames: i16,
    /// Cancel flags (`bits 13/14/15` checked in hold-loop).
    pub cancel_flags: u32,
    pub bac_entry_id_1c: u32,
    /// Primary `#BAC` action index (patched by skill base offset when in a skill BCM).
    pub bac_id: i16,
    /// Additional BAC IDs / parameters in `+0x22..+0x2F`.
    pub aux_22: [u16; 7],
    /// Index of the next sibling node (resolved from `+0x30` byte offset).
    pub sibling: Option<usize>,
    /// Index of the first child node (resolved from `+0x34` byte offset).
    pub child: Option<usize>,
    /// Index of the loop/continuation node (resolved from `+0x38` byte offset).
    pub loop_node: Option<usize>,
    /// Raw `+0x3C..+0x4B` fields (e.g. parent/back-links or cost params).
    pub aux_3c: [u32; 4],
    /// Cancel-mask receiver type (`1..11` switch vs active cancel mask; `5/12` dedup).
    pub receiver_type: i32,
    pub unk50: u16,
    /// Mob state condition flag byte (`+0x52`).
    pub mob_cond: u8,
    /// Stamina the entry costs (`+0x54`).
    pub stamina_cost: u32,
    /// `+0x5C`: Ki threshold (`> 0` requires at least `ki_limit`, `< 0` at most `-ki_limit`).
    pub ki_limit: i16,
    /// `+0x60`: IEEE-754 f32 bits of health-ratio threshold (`Mob::vf57`, `m_healthRate60`).
    pub health_rate_bits: u32,
    /// `+0x64`: the stage of a transformation that the entry starts, from 0
    /// (`m_formLevel64`).
    pub form_stage: i16,
    /// `+0x66`: the only transformation it works in, or -1 (`m_form66`).
    pub form: i16,
    /// `extra_flags::*` mask.
    pub extra_flags: u8,
    /// `+0x6C`: `1` = created characters only, `2..=9` = models `0x64..=0x6B`.
    pub model: u8,
}

impl BcmEntry {
    /// Temporal Holy Ray (see [`BcmEntry::special`]).
    pub const SETS_CLOCKS: u16 = 3;

    /// `+0x2A`: `#BAC` id used instead of [`BcmEntry::bac_id`] in the air.
    pub fn air_bac_id(&self) -> Option<i16> {
        Some(self.aux_22[4] as i16).filter(|&id| id >= 0)
    }

    /// `+0x2C`: `#BAC` id used instead of the others while a target is locked.
    pub fn target_bac_id(&self) -> Option<i16> {
        Some(self.aux_22[5] as i16).filter(|&id| id >= 0)
    }

    /// `+0x2E`: [`BcmEntry::SETS_CLOCKS`] for skills that place up to three
    /// clocks, one of each size.
    pub fn special(&self) -> u16 {
        self.aux_22[6]
    }

    /// `+0x40`: ki the entry costs.
    pub fn ki_cost(&self) -> u16 {
        self.aux_3c[1] as u16
    }

    /// `+0x42`: health the entry costs (`m_healthCost42`).
    pub fn health_cost(&self) -> u16 {
        (self.aux_3c[1] >> 16) as u16
    }

    /// `+0x44` (`m_cost44`): another cost, not read yet. An entry that has it
    /// gives no ki.
    pub fn cost_44(&self) -> f32 {
        f32::from_bits(self.aux_3c[2])
    }

    /// `+0x50`: health threshold (`m_healthLimit50`; `> 0` minimum, `< 0` maximum).
    pub fn health_limit(&self) -> i16 {
        self.unk50 as i16
    }

    /// `+0x60`: health ratio threshold (`m_healthRate60`; `> 0` minimum, `< 0` maximum).
    pub fn health_rate(&self) -> f32 {
        f32::from_bits(self.health_rate_bits)
    }
}

/// Parsed `#BCM` command tree (`Command.h::BcmFile`).
#[derive(Debug, Clone)]
pub struct BcmFile {
    pub unk04: u32,
    pub entries_offset: u32,
    pub entries: Vec<BcmEntry>,
}

impl BcmFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#BCM")?;
        check(d, 0, 0x10)?;
        let unk04 = u32_at(d, 0x04)?;
        let entry_count = u32_at(d, 0x08)? as usize;
        let entries_offset = u32_at(d, 0x0C)?;
        let base = entries_offset as usize;
        if base < 0x10 {
            return Err(FormatError::Unsupported("BCM entries_offset < 0x10"));
        }
        check(d, base, entry_count * BCM_ENTRY_SIZE)?;

        let resolve_idx = |off: u32| -> Option<usize> {
            let o = off as usize;
            if o < base || !(o - base).is_multiple_of(BCM_ENTRY_SIZE) {
                return None;
            }
            let idx = (o - base) / BCM_ENTRY_SIZE;
            (idx < entry_count).then_some(idx)
        };

        let mut entries = Vec::with_capacity(entry_count);
        for index in 0..entry_count {
            let o = base + index * BCM_ENTRY_SIZE;
            let mut aux_22 = [0u16; 7];
            for (k, slot) in aux_22.iter_mut().enumerate() {
                *slot = u16_at(d, o + 0x22 + k * 2)?;
            }
            let aux_3c = [
                u32_at(d, o + 0x3C)?,
                u32_at(d, o + 0x40)?,
                u32_at(d, o + 0x44)?,
                u32_at(d, o + 0x48)?,
            ];
            entries.push(BcmEntry {
                index,
                unk00: u32_at(d, o)?,
                dir_condition: u32_at(d, o + 0x04)?,
                button_mask: u32_at(d, o + 0x08)?,
                hold_type: BcmHoldType::from(u16_at(d, o + 0x0C)?),
                loop_mode: u16_at(d, o + 0x0E)?,
                activator_state: u16_at(d, o + 0x10)?,
                target_build: u8_at(d, o + 0x12)?,
                level: u8_at(d, o + 0x13)?,
                hold_frames: i16_at(d, o + 0x14)?,
                max_loop_frames: i16_at(d, o + 0x16)?,
                cancel_flags: u32_at(d, o + 0x18)?,
                bac_entry_id_1c: u32_at(d, o + 0x1C)?,
                bac_id: i16_at(d, o + 0x20)?,
                aux_22,
                sibling: resolve_idx(u32_at(d, o + 0x30)?),
                child: resolve_idx(u32_at(d, o + 0x34)?),
                loop_node: resolve_idx(u32_at(d, o + 0x38)?),
                aux_3c,
                receiver_type: i32_at(d, o + 0x4C)?,
                unk50: u16_at(d, o + 0x50)?,
                mob_cond: u8_at(d, o + 0x52)?,
                stamina_cost: u32_at(d, o + 0x54)?,
                ki_limit: i16_at(d, o + 0x5C)?,
                health_rate_bits: u32_at(d, o + 0x60)?,
                form_stage: i16_at(d, o + 0x64)?,
                form: i16_at(d, o + 0x66)?,
                extra_flags: u8_at(d, o + 0x68)?,
                model: u8_at(d, o + 0x6C)?,
            });
        }

        Ok(Self {
            unk04,
            entries_offset,
            entries,
        })
    }

    pub fn root(&self) -> Option<&BcmEntry> {
        self.entries.first()
    }

    pub fn get(&self, index: usize) -> Option<&BcmEntry> {
        self.entries.get(index)
    }

    /// Iterates the direct child chain (`entry.child` followed by `.sibling` links).
    pub fn children_of(&self, entry_index: usize) -> BcmSiblingIter<'_> {
        let next = self.entries.get(entry_index).and_then(|e| e.child);
        BcmSiblingIter {
            file: self,
            next,
            remaining: self.entries.len(),
        }
    }
}

pub struct BcmSiblingIter<'a> {
    file: &'a BcmFile,
    next: Option<usize>,
    remaining: usize,
}

impl<'a> Iterator for BcmSiblingIter<'a> {
    type Item = &'a BcmEntry;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let idx = self.next?;
        self.remaining -= 1;
        let entry = self.file.entries.get(idx)?;
        self.next = entry.sibling;
        Some(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_bcm_tree() {
        let mut buf = vec![0u8; 0x10 + 3 * BCM_ENTRY_SIZE];
        buf[0..4].copy_from_slice(b"#BCM");
        buf[0x08..0x0C].copy_from_slice(&3u32.to_le_bytes());
        buf[0x0C..0x10].copy_from_slice(&0x10u32.to_le_bytes());

        // Root (0) -> child = 1 (offset 0x80)
        buf[0x10 + 0x34..0x10 + 0x38]
            .copy_from_slice(&(0x10u32 + BCM_ENTRY_SIZE as u32).to_le_bytes());

        // Node 1 (offset 0x80): Light press -> bac_id 100, sibling = 2 (offset 0xF0)
        let n1 = 0x10 + BCM_ENTRY_SIZE;
        buf[n1 + 0x08..n1 + 0x0C].copy_from_slice(&button_bits::LIGHT.to_le_bytes());
        buf[n1 + 0x20..n1 + 0x22].copy_from_slice(&100i16.to_le_bytes());
        buf[n1 + 0x30..n1 + 0x34]
            .copy_from_slice(&(0x10u32 + 2 * BCM_ENTRY_SIZE as u32).to_le_bytes());

        // Node 2 (offset 0xF0): Heavy hold -> bac_id 200
        let n2 = 0x10 + 2 * BCM_ENTRY_SIZE;
        buf[n2 + 0x08..n2 + 0x0C].copy_from_slice(&button_bits::HEAVY.to_le_bytes());
        buf[n2 + 0x0C..n2 + 0x0E].copy_from_slice(&2u16.to_le_bytes());
        buf[n2 + 0x14..n2 + 0x16].copy_from_slice(&15i16.to_le_bytes());
        buf[n2 + 0x20..n2 + 0x22].copy_from_slice(&200i16.to_le_bytes());

        let bcm = BcmFile::parse(&buf).unwrap();
        let children: Vec<_> = bcm.children_of(0).collect();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].button_mask, button_bits::LIGHT);
        assert_eq!(children[0].bac_id, 100);
        assert_eq!(children[0].hold_type, BcmHoldType::PressEdge);
        assert_eq!(children[1].button_mask, button_bits::HEAVY);
        assert_eq!(children[1].bac_id, 200);
        assert_eq!(children[1].hold_type, BcmHoldType::HeldDuration);
        assert_eq!(children[1].hold_frames, 15);
    }
}
