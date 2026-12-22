//! `#BDM` (Battle Damage) parser: what a hitbox does to whoever it hits.
//!
//! A BAC hitbox item names a BDM entry by id. Each entry holds ten versions
//! of the same hit; the state of the fighter being hit picks one
//! (`Mob::vf74`, [`state_index`]).
//!
//! The layout comes from the decomp's `Hit.h` (`BdmFile`, `BdmEntry`,
//! `BdmSubEntry`). The game copies the chosen version whole to `Mob +0x1d94`
//! (0x1400e6aa0), so the fields named here are the ones whose meaning the
//! `Mob` and `MobShareState*` code shows by reading that copy. The rest stay
//! readable through [`BdmSubEntry::raw`].

use crate::bin_util::*;
use crate::{FormatError, Result};

/// `sizeof(BdmSubEntry)`.
pub const BDM_SUB_ENTRY_SIZE: usize = 0x80;
/// Versions of the hit in one entry.
pub const BDM_SUB_ENTRY_COUNT: usize = 10;
/// `sizeof(BdmEntry)`: the id, then the ten versions.
pub const BDM_ENTRY_SIZE: usize = 4 + BDM_SUB_ENTRY_COUNT * BDM_SUB_ENTRY_SIZE;

/// Which of an entry's ten versions applies, named after the test in
/// `Mob::vf74` (0x1400c8bf0) that picks it.
pub mod state_index {
    pub const DEFAULT: usize = 0;
    /// In the skill state (an attack or skill of their own).
    pub const SKILL: usize = 1;
    /// Being knocked away (`sub_140120bb0`).
    pub const KNOCKED_AWAY: usize = 2;
    /// Hit from behind, also through a guard.
    pub const FROM_BEHIND: usize = 3;
    /// Bouncing off the ground.
    pub const BOUND: usize = 4;
    pub const GUARD: usize = 5;
    /// Stunned or in another disabling state (`sub_140120b90`, 0x27..0x2d).
    pub const DISABLED: usize = 6;
    pub const SKILL_FROM_BEHIND: usize = 7;
    /// Knocked away by damage type 6 or 0x15.
    pub const KNOCKED_AWAY_TYPE_6: usize = 8;
    /// Lying on the ground.
    pub const DOWN: usize = 9;
}

/// [`BdmSubEntry::flags`] bits with a reader in the decomp.
pub mod hit_flags {
    /// Height, side and strength of the reaction
    /// (`MobShareStateDamage::SelectDamageBacId`).
    pub const HIGH: u32 = 1 << 0;
    pub const MID: u32 = 1 << 1;
    pub const LOW: u32 = 1 << 2;
    pub const LEFT: u32 = 1 << 3;
    pub const RIGHT: u32 = 1 << 4;
    pub const BACK: u32 = 1 << 5;
    pub const LIGHT: u32 = 1 << 7;
    pub const MEDIUM: u32 = 1 << 8;
    pub const HEAVY: u32 = 1 << 9;
    /// Pulls the victim to the attack instead of pushing (`Mob::ChangeState`).
    pub const PULL: u32 = 1 << 14;
    /// Knocked to the floor without a bounce (`MobShareStateFloatDown`).
    pub const NO_BOUNCE: u32 = 1 << 23;
    /// Of the entry's first version: keeps the guard version from applying
    /// just because of a guarding status (`Mob::vf74`'s `arg3`).
    pub const IGNORE_GUARD_STATUS: u32 = 1 << 27;
}

/// One version of a hit (`BdmSubEntry`, 0x80 bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BdmSubEntry {
    /// Kind of reaction: 6 and 0x15 count as their own knock-away kind, 0xa
    /// is a grab, 0x14 the heavy stamina break, 0x16 never sent online.
    pub damage_type: u16,
    pub damage_secondary: u16,
    pub damage_amount: u16,
    pub damage_special: u16,
    /// Push along the hit direction, per frame, and how fast it fades
    /// (`Mob +0x1dbc` / `+0x1dc0`).
    pub push_speed: f32,
    pub push_decay: f32,
    /// Added, plus one, to the invincible time of a fighter another machine
    /// runs, in frames.
    pub remote_time: i16,
    /// Launch velocity of a knock-away (`Mob +0x1dd0`).
    pub launch: [f32; 3],
    /// Vertical acceleration during a knock-away (`Mob +0x1ddc`).
    pub launch_accel_y: f32,
    /// Frames a pull takes (`Mob +0x1de2`).
    pub pull_time: u16,
    /// Frames of invincibility after the hit; negative for the default.
    pub invincible_time: i16,
    /// Bad statuses the hit causes (bits 0 and 16..=20).
    pub status: u32,
    /// How long a stun-like state or status lasts; the common reaction
    /// state reads an action id from it instead.
    pub status_time: f32,
    /// Button mashing needed to get out of a stop state.
    pub mash: f32,
    /// [`hit_flags`].
    pub flags: u32,
    /// The whole record as stored.
    pub raw: [u8; BDM_SUB_ENTRY_SIZE],
}

impl BdmSubEntry {
    fn parse(d: &[u8], o: usize) -> Result<Self> {
        let mut raw = [0; BDM_SUB_ENTRY_SIZE];
        raw.copy_from_slice(slice_at(d, o, BDM_SUB_ENTRY_SIZE)?);
        Ok(Self {
            damage_type: u16_at(&raw, 0x00)?,
            damage_secondary: u16_at(&raw, 0x02)?,
            damage_amount: u16_at(&raw, 0x04)?,
            damage_special: u16_at(&raw, 0x06)?,
            push_speed: f32_at(&raw, 0x28)?,
            push_decay: f32_at(&raw, 0x2C)?,
            remote_time: i16_at(&raw, 0x32)?,
            launch: f32s_at(&raw, 0x3C)?,
            launch_accel_y: f32_at(&raw, 0x48)?,
            pull_time: u16_at(&raw, 0x4E)?,
            invincible_time: i16_at(&raw, 0x50)?,
            status: u32_at(&raw, 0x54)?,
            status_time: f32_at(&raw, 0x5C)?,
            mash: f32_at(&raw, 0x60)?,
            flags: u32_at(&raw, 0x64)?,
            raw,
        })
    }
}

/// One hit (`BdmEntry`, 0x504 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct BdmEntry {
    pub id: i32,
    /// Indexed by [`state_index`].
    pub sub_entries: [BdmSubEntry; BDM_SUB_ENTRY_COUNT],
}

/// Parsed `#BDM` file.
#[derive(Debug, Clone, Default)]
pub struct BdmFile {
    /// In file order: ids need not be sorted or contiguous.
    pub entries: Vec<BdmEntry>,
}

impl BdmFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#BDM")?;
        let count = i32_at(d, 0x08)?;
        let base = u32_at(d, 0x0C)? as usize;
        if count <= 0 {
            return Ok(Self::default());
        }
        if base < 0x10 {
            return Err(FormatError::Unsupported("BDM entry table offset < 0x10"));
        }
        let count = count as usize;
        check(d, base, count.saturating_mul(BDM_ENTRY_SIZE))?;
        let entries = (0..count)
            .map(|i| {
                let o = base + i * BDM_ENTRY_SIZE;
                let first = BdmSubEntry::parse(d, o + 4)?;
                let mut sub_entries = [first; BDM_SUB_ENTRY_COUNT];
                for (k, sub) in sub_entries.iter_mut().enumerate().skip(1) {
                    *sub = BdmSubEntry::parse(d, o + 4 + k * BDM_SUB_ENTRY_SIZE)?;
                }
                Ok(BdmEntry {
                    id: i32_at(d, o)?,
                    sub_entries,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { entries })
    }

    /// `BdmFile::FindEntry`: the first entry with this id.
    pub fn find(&self, id: i32) -> Option<&BdmEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(ids: &[i32]) -> Vec<u8> {
        // The table does not have to follow the header directly.
        const BASE: usize = 0x20;
        let mut d = vec![0u8; BASE + ids.len() * BDM_ENTRY_SIZE];
        d[..4].copy_from_slice(b"#BDM");
        d[4..6].copy_from_slice(&0xFFFEu16.to_le_bytes());
        d[8..12].copy_from_slice(&(ids.len() as i32).to_le_bytes());
        d[12..16].copy_from_slice(&(BASE as u32).to_le_bytes());
        for (i, id) in ids.iter().enumerate() {
            let o = BASE + i * BDM_ENTRY_SIZE;
            d[o..o + 4].copy_from_slice(&id.to_le_bytes());
            for k in 0..BDM_SUB_ENTRY_COUNT {
                let s = o + 4 + k * BDM_SUB_ENTRY_SIZE;
                let amount = (i * 100 + k) as u16;
                d[s + 4..s + 6].copy_from_slice(&amount.to_le_bytes());
                d[s + 0x28..s + 0x2C].copy_from_slice(&0.25f32.to_le_bytes());
                d[s + 0x44..s + 0x48].copy_from_slice(&(-1.5f32).to_le_bytes());
                d[s + 0x50..s + 0x52].copy_from_slice(&(-1i16).to_le_bytes());
                d[s + 0x64..s + 0x68].copy_from_slice(&hit_flags::PULL.to_le_bytes());
            }
        }
        d
    }

    #[test]
    fn parses_entries_and_all_ten_versions() {
        let bdm = BdmFile::parse(&file(&[7, 300, 12])).unwrap();
        assert_eq!(bdm.entries.len(), 3);
        let e = bdm.find(300).unwrap();
        for (k, s) in e.sub_entries.iter().enumerate() {
            assert_eq!(s.damage_amount as usize, 100 + k);
            assert_eq!(s.push_speed, 0.25);
            assert_eq!(s.launch, [0.0, 0.0, -1.5]);
            assert_eq!(s.invincible_time, -1);
            assert_eq!(s.flags, hit_flags::PULL);
        }
        assert!(bdm.find(8).is_none());
    }

    #[test]
    fn duplicate_ids_give_the_first_entry() {
        let bdm = BdmFile::parse(&file(&[5, 5])).unwrap();
        assert_eq!(bdm.find(5).unwrap().sub_entries[0].damage_amount, 0);
    }

    #[test]
    fn rejects_broken_files_and_accepts_empty_ones() {
        let mut d = file(&[1, 2]);
        d.truncate(d.len() - 1);
        assert!(BdmFile::parse(&d).is_err());
        let mut d = file(&[1]);
        d[12..16].copy_from_slice(&8u32.to_le_bytes());
        assert!(BdmFile::parse(&d).is_err());
        d[8..12].copy_from_slice(&0i32.to_le_bytes());
        assert!(BdmFile::parse(&d).unwrap().entries.is_empty());
        assert!(BdmFile::parse(b"#BAC").is_err());
        // A huge count must not overflow or allocate.
        let mut d = file(&[1]);
        d[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(BdmFile::parse(&d).is_err());
    }
}
