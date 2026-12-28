//! `#CST` (`chara_select_table.cst`): the characters of the select screen, in
//! its order, and their costumes.
//!
//! The columns are read from `DBXV2.exe` (0x1405e5a60).

use crate::Result;
use crate::bin_util::*;

const ROW_SIZE: usize = 0x3C;
/// The code of the created characters' places.
const CREATED: &str = "HUM";

/// What can be picked in one place of the character screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectSlot {
    pub costumes: Vec<SelectCostume>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectCostume {
    /// Three letters. Some places also have costumes of another character:
    /// one body in the hands of someone else.
    pub code: String,
    pub costume: u32,
    /// Picks between fighters with the same costume and other skills.
    pub preset: u32,
    /// What it comes with, one bit each
    /// ([`OwnedDlc::opens`](crate::owned_dlc::OwnedDlc::opens)).
    pub keys: u64,
    /// Costumes that only show up once something else is in the save file,
    /// such as the partners that somebody customized.
    pub is_hidden: bool,
}

impl SelectCostume {
    /// A character the player made, or an empty place for one.
    pub fn is_created(&self) -> bool {
        self.code == CREATED
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectTable {
    pub slots: Vec<SelectSlot>,
}

impl SelectTable {
    /// In `data.cpk`.
    pub const PATH: &'static str = "data/system/chara_select_table.cst";

    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#CST")?;
        let count = u32_at(d, 0x0C)? as usize;
        check(d, 0x10, count.saturating_mul(ROW_SIZE))?;
        let mut slots: Vec<SelectSlot> = Vec::new();
        for at in (0..count).map(|i| 0x10 + i * ROW_SIZE) {
            // The first costume opens a new place.
            if u32_at(d, at)? == 0 || slots.is_empty() {
                slots.push(SelectSlot::default());
            }
            let costume = SelectCostume {
                code: fixed_str_at(d, at + 4, 4)?,
                costume: u32::from(u16_at(d, at + 8)?),
                preset: u32::from(u16_at(d, at + 0x0A)?),
                keys: u64::from(u32_at(d, at + 0x14)?) | u64::from(u32_at(d, at + 0x18)?) << 32,
                is_hidden: u32_at(d, at + 0x1C)? != 0 || u32_at(d, at + 0x2C)? != 0,
            };
            if let Some(slot) = slots.last_mut() {
                slot.costumes.push(costume);
            }
        }
        Ok(Self { slots })
    }

    /// The places that keep a costume for which `is_shown`.
    pub fn filtered(&self, is_shown: impl Fn(&SelectCostume) -> bool) -> Self {
        let slots = self.slots.iter().map(|slot| SelectSlot {
            costumes: (slot.costumes.iter().filter(|c| is_shown(c)))
                .cloned()
                .collect(),
        });
        Self {
            slots: slots.filter(|slot| !slot.costumes.is_empty()).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: u32, code: &str, [costume, preset]: [u16; 2], keys: u32, hidden: u32) -> Vec<u8> {
        let mut row = index.to_le_bytes().to_vec();
        row.extend(format!("{code}\0").bytes());
        row.extend(costume.to_le_bytes());
        row.extend(preset.to_le_bytes());
        row.extend([0; 8]);
        row.extend(keys.to_le_bytes());
        row.extend([0; 4]);
        row.extend(hidden.to_le_bytes());
        row.resize(ROW_SIZE, 0);
        row
    }

    fn file(rows: &[Vec<u8>]) -> Vec<u8> {
        let mut d = b"#CST\xFE\xFF\0\0\0\0\0\0".to_vec();
        d.extend((rows.len() as u32).to_le_bytes());
        d.extend(rows.concat());
        d
    }

    #[test]
    fn groups_costumes_and_leaves_places_out() {
        let table = SelectTable::parse(&file(&[
            row(0, "HUM", [0, 0], 1, 0),
            row(0, "GOK", [0, 0], 1, 0),
            row(1, "GOK", [10, 1], 1, 0),
            row(2, "GOK", [30, 0], 0x100, 0),
            row(3, "GOK", [50, 0], 1, 1),
            row(0, "BJK", [0, 0], 0x10, 0),
        ]))
        .unwrap();
        assert_eq!(table.slots.len(), 3);
        assert_eq!(table.slots[1].costumes[1].preset, 1);
        let shown = table.filtered(|c| c.keys == 1 && !c.is_hidden && !c.is_created());
        let costumes: Vec<_> = shown.slots[0].costumes.iter().map(|c| c.costume).collect();
        assert_eq!((shown.slots.len(), costumes), (1, vec![0, 10]));
    }

    #[test]
    fn rejects_a_cut_off_file() {
        let whole = file(&[row(0, "GOK", [0, 0], 1, 0)]);
        assert!(SelectTable::parse(&whole[..whole.len() - 1]).is_err());
    }
}
