//! DUAL ultimates: which ones there are (`#CNS`), and which characters know
//! which (`#CNC`).
//!
//! Layout from how `CombinationManager::CanBePartner` and the states of the
//! fighters in such an attack read the files, and from the files themselves.

use crate::bin_util::{expect_magic, fixed_str_at, i16_at, slice_at, u16_at, u32_at};
use crate::{FormatError, Result};

pub const SKILLS_PATH: &str = "data/system/combination_skill.cns";
pub const SETS_PATH: &str = "data/system/combination_skill.cnc";
pub const PATHS: [&str; 2] = [SKILLS_PATH, SETS_PATH];

const SKILL_SIZE: usize = 0xB4;
const SET_SIZE: usize = 0xC;
/// How many characters a skill can name as partners.
const PARTNERS: usize = 8;

/// What an attack takes from a fighter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Price {
    Ki(i16),
    Health(i16),
    Stamina(i16),
}

/// A DUAL ultimate. The actions are entries of its own `.bac`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DualSkill {
    /// Its short name, as in the list of skills (`SkillSpec::code`).
    pub code: String,
    /// What the sets go by. Not the number in the list of skills.
    pub id: i16,
    /// What the three do. The file has other ones for some voices, which are
    /// left out.
    pub owner_action: i16,
    pub partner_action: i16,
    /// While the target flies to where the attack takes place, and there.
    pub flight_action: i16,
    pub target_action: i16,
    /// The characters that can join besides those who know it, by their ids
    /// in `char_model_spec.cms`.
    pub partners: Vec<i16>,
}

/// The DUAL ultimates that a character knows in one of its skill sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DualSet {
    pub chara: u16,
    pub costume: u16,
    pub preset: u16,
    pub skills: [i16; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combinations {
    /// What the first blow and the one that joins cost.
    pub start_price: Price,
    pub join_price: Price,
    pub skills: Vec<DualSkill>,
    pub sets: Vec<DualSet>,
}

fn price(d: &[u8], at: usize) -> Result<Price> {
    let amount = i16_at(d, at + 2)?;
    Ok(match u16_at(d, at)? {
        0 => Price::Ki(amount),
        1 => Price::Health(amount),
        2 => Price::Stamina(amount),
        _ => return Err(FormatError::Unsupported("unknown price of a DUAL ultimate")),
    })
}

fn skill(d: &[u8], at: usize) -> Result<DualSkill> {
    let id = |offset: usize| i16_at(d, at + offset);
    let partners = (0..PARTNERS)
        .map(|i| id(0xA0 + i * 2))
        .collect::<Result<Vec<_>>>()?;
    Ok(DualSkill {
        code: fixed_str_at(d, at, 4)?,
        id: id(0x08)?,
        owner_action: id(0x0A)?,
        partner_action: id(0x4C)?,
        flight_action: id(0x8E)?,
        target_action: id(0x92)?,
        partners: partners.into_iter().filter(|p| *p >= 0).collect(),
    })
}

impl Combinations {
    /// In the order of [`PATHS`].
    pub fn parse(skills: &[u8], sets: &[u8]) -> Result<Self> {
        expect_magic(skills, b"#CNS")?;
        expect_magic(sets, b"#CNC")?;
        let prices = u32_at(skills, 0x0C)? as usize;
        let first = u32_at(skills, 0x10)? as usize;
        let count = i16_at(skills, 0x08)?.max(0) as usize;
        slice_at(skills, first, count * SKILL_SIZE)?;
        let list = (0..count)
            .map(|i| skill(skills, first + i * SKILL_SIZE))
            .collect::<Result<_>>()?;

        let first = u32_at(sets, 0x08)? as usize;
        let count = i16_at(sets, 0x06)?.max(0) as usize;
        slice_at(sets, first, count * SET_SIZE)?;
        let sets = (0..count)
            .map(|i| {
                let at = first + i * SET_SIZE;
                Ok(DualSet {
                    chara: u16_at(sets, at)?,
                    costume: u16_at(sets, at + 2)?,
                    preset: u16_at(sets, at + 4)?,
                    skills: [
                        i16_at(sets, at + 6)?,
                        i16_at(sets, at + 8)?,
                        i16_at(sets, at + 10)?,
                    ],
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            start_price: price(skills, prices)?,
            join_price: price(skills, prices + 4)?,
            skills: list,
            sets,
        })
    }

    /// The DUAL ultimate with this short name.
    pub fn skill(&self, code: &str) -> Option<&DualSkill> {
        self.skills.iter().find(|s| s.code == code)
    }

    /// The ids of those that a character knows with a costume and skill set.
    pub fn known_by(&self, chara: u32, costume: u32, preset: u32) -> Vec<i16> {
        let wanted = (chara, costume, preset);
        let set = self
            .sets
            .iter()
            .find(|s| (s.chara.into(), s.costume.into(), s.preset.into()) == wanted);
        let skills = set.map_or(&[][..], |s| &s.skills);
        skills.iter().copied().filter(|id| *id >= 0).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut [u8], at: usize, value: i16) {
        d[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn files() -> [Vec<u8>; 2] {
        let mut skills = vec![0xFF; 0x1C + SKILL_SIZE];
        skills[..4].copy_from_slice(b"#CNS");
        put(&mut skills, 0x08, 1);
        skills[0x0C..0x10].copy_from_slice(&0x14u32.to_le_bytes());
        skills[0x10..0x14].copy_from_slice(&0x1Cu32.to_le_bytes());
        for (i, value) in [0, 300, 2, 100].into_iter().enumerate() {
            put(&mut skills, 0x14 + i * 2, value);
        }
        let at = 0x1C;
        skills[at..at + 4].copy_from_slice(b"CKMV");
        for (offset, value) in [
            (0x08, 7),
            (0x0A, 0),
            (0x4C, 10),
            (0x8E, 20),
            (0x92, 21),
            (0xA0, 3),
            (0xA2, 9),
        ] {
            put(&mut skills, at + offset, value);
        }
        let mut sets = vec![0; 0x0C + SET_SIZE];
        sets[..4].copy_from_slice(b"#CNC");
        put(&mut sets, 0x06, 1);
        put(&mut sets, 0x08, 0x0C);
        for (i, value) in [5, 1, 2, 7, -1, -1].into_iter().enumerate() {
            put(&mut sets, 0x0C + i * 2, value);
        }
        [skills, sets]
    }

    #[test]
    fn reads_skills_prices_and_sets() {
        let [skills, sets] = files();
        let all = Combinations::parse(&skills, &sets).unwrap();
        assert_eq!(all.start_price, Price::Ki(300));
        assert_eq!(all.join_price, Price::Stamina(100));
        let skill = all.skill("CKMV").unwrap();
        assert_eq!((skill.id, skill.partner_action), (7, 10));
        assert_eq!((skill.flight_action, skill.target_action), (20, 21));
        assert_eq!(skill.partners, [3, 9]);
        assert_eq!(all.known_by(5, 1, 2), [7]);
        assert!(all.known_by(5, 1, 0).is_empty());
        assert!(all.skill("GCC").is_none());
    }

    #[test]
    fn a_cut_file_is_an_error() {
        let [skills, sets] = files();
        assert!(Combinations::parse(&skills[..0x40], &sets).is_err());
        assert!(Combinations::parse(&skills, &sets[..0x10]).is_err());
    }
}
