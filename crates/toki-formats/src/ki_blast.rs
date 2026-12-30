//! The types of ki blasts that a created character can fire. The race has one,
//! which a Super Soul can replace (`DBXV2.exe` 0x140618d30).

use crate::avatar::Race;
use crate::skill::{BLAST_SLOT, first_id};

/// The first type's number in `custom_skill.cus`; the others follow.
const FIRST: i16 = 1080;
/// What the game's menus call them (texts `ITM_STR_02_015` to `_031`). Some
/// types share a name.
const NAMES: [&str; 11] = [
    "Power Ki Blast",
    "Rush Ki Blast",
    "Bomb Ki Blast",
    "Homing Ki Blast",
    "Paralyze Ki Blast",
    "Power Ki Blast",
    "Power Ki Blast",
    "Rush Ki Blast",
    "Stone",
    "Gamma Beam (Red)",
    "Gamma Beam (Blue)",
];
/// By race, from a table at 0x1410d6fd0.
const OF_RACES: [u8; 8] = [0, 0, 1, 1, 3, 4, 2, 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KiBlast(u8);

impl KiBlast {
    fn new(index: i32) -> Option<Self> {
        let index = u8::try_from(index).ok()?;
        (usize::from(index) < NAMES.len()).then_some(Self(index))
    }

    /// The number in a Super Soul's item. 0 keeps the race's type.
    pub fn of_item(number: i32) -> Option<Self> {
        Self::new(number.checked_sub(1)?)
    }

    pub fn of_race(race: Race) -> Self {
        Self(OF_RACES[race as usize])
    }

    pub fn of_skill(id: i16) -> Option<Self> {
        Self::new(i32::from(id) - i32::from(first_id(BLAST_SLOT) + FIRST))
    }

    /// The skill of [`BLAST_SLOT`] that fires it.
    pub fn skill(self) -> i16 {
        first_id(BLAST_SLOT) + FIRST + i16::from(self.0)
    }

    pub fn name(self) -> &'static str {
        NAMES[usize::from(self.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_have_names_and_skills() {
        assert_eq!(KiBlast::of_item(0), None);
        assert_eq!(KiBlast::of_item(12), None);
        assert_eq!(KiBlast::of_item(-1), None);
        let bomb = KiBlast::of_item(3).unwrap();
        assert_eq!((bomb.name(), bomb.skill()), ("Bomb Ki Blast", 21082));
        assert_eq!(KiBlast::of_skill(21082), Some(bomb));
        assert_eq!(KiBlast::of_skill(21091), None);
        assert_eq!(KiBlast::of_skill(-1), None);
        assert_eq!(KiBlast::of_race(Race::Namekian).name(), "Homing Ki Blast");
    }
}
