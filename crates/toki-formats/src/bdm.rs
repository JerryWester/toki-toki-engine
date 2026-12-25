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
/// Size of a version in the older layout. The characters that still use it
/// (`GHM`, `CL4`, ... 25 of the 144 in `data.cpk`) have no flag for it in the
/// header, only a smaller table.
const OLD_SUB_ENTRY_SIZE: usize = 0x6C;
/// Where the newer layout has eight more bytes.
const OLD_SPLIT: usize = 0x20;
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
    /// Forces front-facing blowdown reaction even if hit from behind (`MobShareStateBlowDown`).
    pub const FORCE_FRONT: u32 = 1 << 28;
    /// Unblockable / cannot be Just-Guarded (`Mob::vf70`).
    pub const UNBLOCKABLE: u32 = 1 << 30;
    /// Heals the victim instead of dealing damage (`Mob::vf70`).
    pub const HEAL: u32 = 1 << 16;
    /// Deals damage as a percentage of max HP (`Mob::vf70`).
    pub const SHARE_HP: u32 = 1 << 17;
    /// Clears victim's lock-on target (`Mob::vf76`).
    pub const CLEAR_LOCK: u32 = 1 << 18;
    /// Ignores walls when choosing throw direction (`MobStateUtil::CalcThrow`, `0x8000`).
    pub const THROW_IGNORE_WALLS: u32 = 1 << 15;
    /// Steers knockback launch toward attacker's facing/velocity (`MobStateUtil::CalcThrow`, `0x200000`).
    pub const THROW_STEERED: u32 = 1 << 21;
}

/// [`BdmSubEntry::damage_type`] codes mapped to fighter states by `Mob::Func0E1590`.
pub mod damage_type {
    pub const NONE: u16 = 0x00;
    pub const GUARD: u16 = 0x01;
    pub const GUARD_BREAK: u16 = 0x02;
    pub const NORMAL: u16 = 0x03;
    pub const YOROKE: u16 = 0x04;
    pub const FLOAT_LOW: u16 = 0x05;
    pub const FLOAT_HIGH: u16 = 0x06;
    pub const BLOW_DOWN: u16 = 0x07;
    pub const FLOAT_BACK: u16 = 0x08;
    pub const SPIN_DOWN: u16 = 0x09;
    pub const GRAB: u16 = 0x0A;
    pub const KUZURE_DOWN: u16 = 0x0B;
    pub const HEAVY_STAMINA_BREAK: u16 = 0x14;
    pub const FLOAT_STAMINA_BREAK: u16 = 0x15;
    pub const RECEIVE: u16 = 0x16;
    pub const LARGE_SHOT: u16 = 0x18;
    pub const BLOW_A: u16 = 0x19;
    pub const BLOW_B: u16 = 0x1A;
    pub const BLOW_C: u16 = 0x1B;
    pub const BLOW_D: u16 = 0x1C;
    pub const NO_REACTION_1D: u16 = 0x1D;
}

/// One hit-effect slot stored inside a [`BdmSubEntry`] (`+0x10..+0x28`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BdmEffectEntry {
    /// Effect ID in the target `.eepk`; negative means none.
    pub effect_id: i16,
    /// Body bone slot to attach to (or negative for contact point / default).
    pub bone: i16,
    /// Bank/place selector (`0` = `BTL_CMN.eepk`, `6` = active skill).
    pub place: i8,
}

/// One version of a hit (`BdmSubEntry`, 0x80 bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BdmSubEntry {
    /// Kind of reaction: 6 and 0x15 count as their own knock-away kind, 0xa
    /// is a grab, 0x14 the heavy stamina break, 0x16 never sent online.
    pub damage_type: u16,
    /// Added to the damage of the hitbox item itself (`Mob::vf70`), so it is
    /// often 0, as throughout `CMN.bdm`. Not to be mixed up with the unknown
    /// value before it at +0x02, which is usually 100.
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
    /// Frames the attacker stands still.
    pub hit_stop: i16,
    /// Shake or view of the camera, as [`crate::bac::BacCamera::kind`]; -1
    /// for none.
    pub camera_kind: i8,
    /// How long it lasts, the hit stop included, in frames.
    pub camera_frames: u16,
    /// The whole record in the newer layout.
    pub raw: [u8; BDM_SUB_ENTRY_SIZE],
}

impl BdmSubEntry {
    fn parse(d: &[u8], o: usize, size: usize) -> Result<Self> {
        let stored = slice_at(d, o, size)?;
        let mut raw = [0; BDM_SUB_ENTRY_SIZE];
        if size == OLD_SUB_ENTRY_SIZE {
            // Lined up on real files: the same fields, eight bytes later
            // from here on. The new bytes start with -1, "none".
            raw[..OLD_SPLIT].copy_from_slice(&stored[..OLD_SPLIT]);
            raw[OLD_SPLIT..OLD_SPLIT + 2].fill(0xFF);
            raw[OLD_SPLIT + 8..size + 8].copy_from_slice(&stored[OLD_SPLIT..]);
        } else {
            raw.copy_from_slice(stored);
        }
        Ok(Self {
            damage_type: u16_at(&raw, 0x00)?,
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
            hit_stop: i16_at(&raw, 0x30)?,
            camera_kind: raw[0x68] as i8,
            camera_frames: u16_at(&raw, 0x6A)?,
            raw,
        })
    }

    /// Share of damage stored as recoverable HP (`MobHitEntry::m_recover08`, `+0x08`).
    pub fn recover_rate(&self) -> f32 {
        f32::from_le_bytes([
            self.raw[0x08],
            self.raw[0x09],
            self.raw[0x0A],
            self.raw[0x0B],
        ])
    }

    /// Knockback gravity-delay / pull duration in frames (`MobHitEntry::m_time4e`, `+0x4E` -> `Timer1e38(0)`).
    pub fn knockback_delay(&self) -> u16 {
        self.pull_time
    }

    /// Recovery / ukemi lock timer in frames (`MobHitEntry::m_stop34`, `+0x34` -> `Timer1e38(1)`).
    pub fn recovery_lock(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x34], self.raw[0x35]])
    }

    /// Ground knockdown lock timer in frames (`MobHitEntry::m_time36`, `+0x36` -> `Timer1e38(2)`).
    pub fn down_lock(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x36], self.raw[0x37]])
    }

    /// Ground bounce lock timer in frames (`MobHitEntry::m_time38`, `+0x38` -> `Timer1e38(3)`).
    pub fn ground_bounce_lock(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x38], self.raw[0x39]])
    }

    /// Throw-steering weight in percent (`Mob::m_hitSteer1dce`, `+0x3A`; `100` = 100%).
    pub fn throw_steer_weight(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x3A], self.raw[0x3B]])
    }

    /// Vanish / Z-vanish lockout timer in frames (`MobHitEntry::m_time72`, `+0x72` -> `Timer1e38(4)`).
    pub fn vanish_lock(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x72], self.raw[0x73]])
    }

    /// Three VFX slots triggered on hit (`MobStatusEffects::m_entries10[3]`, `+0x10..+0x28`).
    ///
    /// Verified against `Mob.h` / `Mob.cpp`: each 8-byte slot holds
    /// `(effect_id: i16, bone: i16, place: i8)` where negative `effect_id` means none,
    /// `place == 0` targets `BTL_CMN.eepk`, and `place == 6` targets the active skill.
    pub fn effects(&self) -> [BdmEffectEntry; 3] {
        let mut out = [BdmEffectEntry::default(); 3];
        for (i, slot) in out.iter_mut().enumerate() {
            let o = 0x10 + i * 8;
            *slot = BdmEffectEntry {
                effect_id: i16::from_le_bytes([self.raw[o], self.raw[o + 1]]),
                bone: i16::from_le_bytes([self.raw[o + 2], self.raw[o + 3]]),
                place: self.raw[o + 4] as i8,
            };
        }
        out
    }

    /// Alternate BDM entry ID used when this hit is lethal (`MobHitEntry::m_lastHitTable4c`, `+0x4C`; `-1` for none).
    pub fn last_hit_table(&self) -> i16 {
        i16::from_le_bytes([self.raw[0x4C], self.raw[0x4D]])
    }

    /// Alternate BDM entry ID used when the victim is stamina-broken (`MobHitEntry::m_breakTable70`, `+0x70`; `-1` for none).
    pub fn break_table(&self) -> i16 {
        i16::from_le_bytes([self.raw[0x70], self.raw[0x71]])
    }

    /// Slow-motion duration for the attacker (`MobHitEntry::m_stop74`, `+0x74`), in frames.
    pub fn attacker_slow_frames(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x74], self.raw[0x75]])
    }

    /// Slow-motion duration for the victim (`MobHitEntry::m_stop76`, `+0x76`), in frames.
    pub fn victim_slow_frames(&self) -> u16 {
        u16::from_le_bytes([self.raw[0x76], self.raw[0x77]])
    }

    /// Slow-motion speed scale for the attacker (`MobHitEntry::m_stop78`, `+0x78`).
    pub fn attacker_slow_rate(&self) -> f32 {
        f32::from_le_bytes([
            self.raw[0x78],
            self.raw[0x79],
            self.raw[0x7A],
            self.raw[0x7B],
        ])
    }

    /// Slow-motion speed scale for the victim (`MobHitEntry::m_stop7c`, `+0x7C`).
    pub fn victim_slow_rate(&self) -> f32 {
        f32::from_le_bytes([
            self.raw[0x7C],
            self.raw[0x7D],
            self.raw[0x7E],
            self.raw[0x7F],
        ])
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
        let entry_size = |size| 4 + BDM_SUB_ENTRY_COUNT * size;
        let table = d.len().saturating_sub(base);
        let size = if table == count.saturating_mul(entry_size(OLD_SUB_ENTRY_SIZE)) {
            OLD_SUB_ENTRY_SIZE
        } else {
            BDM_SUB_ENTRY_SIZE
        };
        check(d, base, count.saturating_mul(entry_size(size)))?;
        let entries = (0..count)
            .map(|i| {
                let o = base + i * entry_size(size);
                let first = BdmSubEntry::parse(d, o + 4, size)?;
                let mut sub_entries = [first; BDM_SUB_ENTRY_COUNT];
                for (k, sub) in sub_entries.iter_mut().enumerate().skip(1) {
                    *sub = BdmSubEntry::parse(d, o + 4 + k * size, size)?;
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
                d[s + 2..s + 4].copy_from_slice(&9999u16.to_le_bytes());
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
    fn reads_the_older_layout() {
        let new = file(&[7, 300]);
        let mut old = new[..0x20].to_vec();
        for e in new[0x20..].chunks(BDM_ENTRY_SIZE) {
            old.extend(&e[..4]);
            for s in e[4..].chunks(BDM_SUB_ENTRY_SIZE) {
                old.extend(&s[..0x20]);
                old.extend(&s[0x28..0x74]);
            }
        }
        let (new, old) = (BdmFile::parse(&new).unwrap(), BdmFile::parse(&old).unwrap());
        assert_eq!(old.entries.len(), 2);
        for (a, b) in new.entries.iter().zip(&old.entries) {
            assert_eq!(a.id, b.id);
            for (a, b) in a.sub_entries.iter().zip(&b.sub_entries) {
                assert_eq!(a.raw[..0x20], b.raw[..0x20]);
                assert_eq!(a.raw[0x28..], b.raw[0x28..]);
                assert_eq!((a.launch, a.flags), (b.launch, b.flags));
            }
        }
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

    #[test]
    fn reads_timer_and_steer_offsets_matching_mob_vf70() {
        let mut d = file(&[0]);
        let s = 0x20 + 4;
        d[s + 0x34..s + 0x36].copy_from_slice(&42u16.to_le_bytes());
        d[s + 0x36..s + 0x38].copy_from_slice(&12u16.to_le_bytes());
        d[s + 0x38..s + 0x3A].copy_from_slice(&5u16.to_le_bytes());
        d[s + 0x3A..s + 0x3C].copy_from_slice(&100u16.to_le_bytes());
        d[s + 0x4E..s + 0x50].copy_from_slice(&8u16.to_le_bytes());
        d[s + 0x72..s + 0x74].copy_from_slice(&18u16.to_le_bytes());
        let bdm = BdmFile::parse(&d).unwrap();
        let sub = &bdm.find(0).unwrap().sub_entries[0];
        assert_eq!(sub.knockback_delay(), 8);
        assert_eq!(sub.recovery_lock(), 42);
        assert_eq!(sub.down_lock(), 12);
        assert_eq!(sub.ground_bounce_lock(), 5);
        assert_eq!(sub.throw_steer_weight(), 100);
        assert_eq!(sub.vanish_lock(), 18);
        assert_eq!(hit_flags::THROW_IGNORE_WALLS, 0x8000);
        assert_eq!(hit_flags::THROW_STEERED, 0x20_0000);
    }

    #[test]
    fn reads_effect_slots_matching_mob_status_effects() {
        let mut d = file(&[0]);
        let s = 0x20 + 4;
        // Slot 0: effect 20, bone 4, place 0 (BTL_CMN)
        d[s + 0x10..s + 0x12].copy_from_slice(&20i16.to_le_bytes());
        d[s + 0x12..s + 0x14].copy_from_slice(&4i16.to_le_bytes());
        d[s + 0x14] = 0;
        // Slot 1: effect -1 (none)
        d[s + 0x18..s + 0x1A].copy_from_slice(&(-1i16).to_le_bytes());
        // Slot 2: effect 50, bone -1, place 6 (skill)
        d[s + 0x20..s + 0x22].copy_from_slice(&50i16.to_le_bytes());
        d[s + 0x22..s + 0x24].copy_from_slice(&(-1i16).to_le_bytes());
        d[s + 0x24] = 6;

        let bdm = BdmFile::parse(&d).unwrap();
        let effects = bdm.find(0).unwrap().sub_entries[0].effects();
        assert_eq!(
            effects[0],
            BdmEffectEntry {
                effect_id: 20,
                bone: 4,
                place: 0
            }
        );
        assert_eq!(effects[1].effect_id, -1);
        assert_eq!(
            effects[2],
            BdmEffectEntry {
                effect_id: 50,
                bone: -1,
                place: 6
            }
        );
    }
}
