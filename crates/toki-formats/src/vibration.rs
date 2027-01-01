//! `battle_cmn_action_vibration.bcv`: how the gamepad shakes
//! (`MobActionVibration` in the game).
//!
//! The strengths that all rumble goes by, and what some states of a fighter
//! and some hits do. The entries' offsets are only marks in the file, since
//! the game works them out as it loads it (`DBXV2.exe` 0x140195f40).

use crate::Result;
use crate::bin_util::*;

pub const VIBRATION_PATH: &str = "data/system/battle_cmn_action_vibration.bcv";

const IDS: usize = 0x20;
const ID_COUNT: usize = 72;
const NO_ENTRY: i32 = -1;
const STRENGTHS: usize = 0x140;
const STRENGTH_COUNT: usize = 6;
const ENTRIES: usize = 0x170;
const ENTRY_SIZE: usize = 12;

/// One rumble. Times are in frames at 60 fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VibrationEntry {
    pub delay: u16,
    pub duration: u16,
    /// For [`VibrationTable::levels`].
    pub strength: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VibrationTable {
    strengths: Vec<(f32, f32)>,
    entries: Vec<Option<VibrationEntry>>,
}

impl VibrationTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#BCV")?;
        let strengths = (0..STRENGTH_COUNT).map(|i| {
            let [left, right] = f32s_at(data, STRENGTHS + i * 8)?;
            Ok((left, right))
        });
        let strengths = strengths.collect::<Result<_>>()?;
        // The entries are in the order of the ids that have one.
        let mut next = ENTRIES;
        let entries = (0..ID_COUNT).map(|id| {
            if i32_at(data, IDS + id * 4)? == NO_ENTRY {
                return Ok(None);
            }
            let at = next;
            next += ENTRY_SIZE;
            Ok(Some(VibrationEntry {
                delay: u16_at(data, at)?,
                duration: u16_at(data, at + 4)?,
                strength: u32_at(data, at + 8)? as usize,
            }))
        });
        let entries = entries.collect::<Result<_>>()?;
        Ok(Self { strengths, entries })
    }

    /// How strong the large motor on the left and the small one on the right
    /// run, from 0 to 1.
    pub fn levels(&self, strength: usize) -> (f32, f32) {
        self.strengths.get(strength).copied().unwrap_or_default()
    }

    pub fn entry(&self, id: usize) -> Option<VibrationEntry> {
        *self.entries.get(id)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_follow_the_order_of_their_ids() {
        let mut data = vec![0; ENTRIES + 2 * ENTRY_SIZE];
        data[..4].copy_from_slice(b"#BCV");
        for id in (0..ID_COUNT).filter(|id| ![3, 70].contains(id)) {
            data[IDS + id * 4..][..4].copy_from_slice(&NO_ENTRY.to_le_bytes());
        }
        data[STRENGTHS + 5 * 8..][..4].copy_from_slice(&0.75f32.to_le_bytes());
        for (i, [delay, duration, strength]) in [[2, 30, 1], [0, 80, 5]].into_iter().enumerate() {
            let entry = &mut data[ENTRIES + i * ENTRY_SIZE..];
            (entry[0], entry[4], entry[8]) = (delay, duration, strength);
        }
        let table = VibrationTable::parse(&data).unwrap();
        let entry = |delay, duration, strength| {
            Some(VibrationEntry {
                delay,
                duration,
                strength,
            })
        };
        assert_eq!(table.entry(3), entry(2, 30, 1));
        assert_eq!(table.entry(70), entry(0, 80, 5));
        assert_eq!((table.entry(4), table.entry(ID_COUNT)), (None, None));
        assert_eq!(table.levels(5), (0.75, 0.0));
        assert_eq!(table.levels(6), (0.0, 0.0));
        assert!(VibrationTable::parse(&data[..data.len() - 1]).is_err());
    }
}
