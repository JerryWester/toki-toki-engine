//! The battle AI's files: rules (`.bai`, and `.bas` for single skills), what an
//! AI mode does in each situation (`ai_table.ait`) and how fast and how well it
//! defends itself (`ai_setting_table.aig`).
//!
//! The decomp has only the conditions of a rule (`BattleAIRule` in
//! `BattleAI.h`). The rest of the layouts was read from `DBXV2.exe`
//! (0x14007f310, 0x14007fd30, 0x1400745d0, 0x140075720).

use crate::Result;
use crate::bin_util::{
    check, cstr_at, expect_magic, f32_at, fixed_str_at, i16_at, i32_at, u16_at, u32_at,
};

/// The rules that every character shares: sections from [`COMMON_SECTION`] on.
pub const COMMON_RULES_PATH: &str = "data/chara/CMN/CMN.bai";
pub const AI_TABLE_PATH: &str = "data/battle/ai_table.ait";
pub const AI_SETTING_PATH: &str = "data/battle/ai_setting_table.aig";

/// Sections with these numbers and above are in [`COMMON_RULES_PATH`], without
/// this offset.
pub const COMMON_SECTION: i32 = 100;

const RULE_SIZE: usize = 0x64;
const BAI_SECTION_SIZE: usize = 24;
const BAS_SECTION_SIZE: usize = 12;

/// One of the up to three things that have to hold for a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiCondition {
    /// 0 the fighter itself, 1 its target, 2 the first enemy.
    pub who: i32,
    /// `BattleAI::Condition`, -1 for none.
    pub kind: i32,
    pub value: i32,
}

/// Something the AI can do, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct AiRule {
    pub name: String,
    /// It is looked at on every tick, not only when the fighter is free.
    pub interrupts: bool,
    pub is_disabled: bool,
    pub conditions: [AiCondition; 3],
    /// How likely it is, against the other rules that apply.
    pub weight: i32,
    /// Only while this table of the section is chosen; -1 always.
    pub table: i32,
    /// `BattleAIMemory::m_order`. In the script of a skill: how to press its
    /// buttons (`m_special184`).
    pub order: i32,
    pub ints: [i32; 2],
    pub floats: [f32; 3],
    /// Seconds without an order afterwards, -1 for none.
    pub pause: f32,
    /// Numbers for the AI's list once the order is done, 0 for none and -1 to
    /// clear it.
    pub adds: i16,
    pub removes: i16,
    /// Frames until [`Self::adds`] happens; 0 for at the end of the order.
    pub adds_after: i32,
    /// Seconds until the rules with the same number can come again.
    pub cooldown: f32,
    pub cooldown_id: i32,
}

impl AiRule {
    fn parse(data: &[u8], o: usize) -> Result<Self> {
        check(data, o, RULE_SIZE)?;
        let mut conditions = [AiCondition {
            who: 0,
            kind: -1,
            value: 0,
        }; 3];
        for (i, c) in conditions.iter_mut().enumerate() {
            c.who = i32_at(data, o + 0x0C + i * 4)?;
            c.kind = i32_at(data, o + 0x18 + i * 4)?;
            c.value = i32_at(data, o + 0x24 + i * 4)?;
        }
        Ok(Self {
            name: fixed_str_at(data, o, 8)?,
            interrupts: i16_at(data, o + 0x08)? != 0,
            is_disabled: i16_at(data, o + 0x0A)? != 0,
            conditions,
            weight: i32_at(data, o + 0x30)?,
            table: i32_at(data, o + 0x34)?,
            order: i32_at(data, o + 0x38)?,
            ints: [i32_at(data, o + 0x3C)?, i32_at(data, o + 0x40)?],
            floats: [
                f32_at(data, o + 0x44)?,
                f32_at(data, o + 0x48)?,
                f32_at(data, o + 0x4C)?,
            ],
            pause: f32_at(data, o + 0x50)?,
            adds: i16_at(data, o + 0x54)?,
            removes: i16_at(data, o + 0x56)?,
            adds_after: i32_at(data, o + 0x58)?,
            cooldown: f32_at(data, o + 0x5C)?,
            cooldown_id: i32_at(data, o + 0x60)?,
        })
    }
}

/// Rules in numbered sections: a character's `.bai`, the common one, or the
/// `.bas` next to a skill's files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiRules {
    pub sections: Vec<Vec<AiRule>>,
}

impl AiRules {
    /// A `.bai` file.
    pub fn parse(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#BAI")?;
        Self::parse_sections(data, BAI_SECTION_SIZE, 0x10)
    }

    /// A `.bas` file.
    pub fn parse_skill(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#BAS")?;
        Self::parse_sections(data, BAS_SECTION_SIZE, 0x04)
    }

    /// The table of sections, whose entries have the number of their rules and
    /// then the place of the first one at `at`.
    fn parse_sections(data: &[u8], size: usize, at: usize) -> Result<Self> {
        let count = u32_at(data, 0x08)? as usize;
        let start = u32_at(data, 0x0C)? as usize;
        let mut sections = Vec::new();
        for i in 0..count {
            let o = start + i * size;
            check(data, o, size)?;
            let rules = u32_at(data, o + at)? as usize;
            let first = u32_at(data, o + at + 4)? as usize;
            sections.push(
                (0..rules)
                    .map(|r| AiRule::parse(data, first + r * RULE_SIZE))
                    .collect::<Result<_>>()?,
            );
        }
        Ok(Self { sections })
    }

    pub fn section(&self, index: i32) -> Option<&[AiRule]> {
        let index = usize::try_from(index).ok()?;
        self.sections.get(index).map(Vec::as_slice)
    }
}

/// Situations an AI mode has something to do in, see [`AiMode::situations`].
pub const SITUATION_COUNT: usize = 19;

/// What to do in one situation. -1 leaves things as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiSituation {
    /// See [`COMMON_SECTION`].
    pub section: i32,
    /// Row of `ai_target_table.ata`: whom to fight, if there are several.
    pub targets: i32,
    /// Row of [`AiSettings`].
    pub setting: i32,
}

/// An AI mode ("preset"): a character's strength in one kind of battle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiMode {
    pub id: i32,
    pub situations: [AiSituation; SITUATION_COUNT],
}

/// `data/battle/ai_table.ait`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiModes {
    pub modes: Vec<AiMode>,
}

impl AiModes {
    pub fn parse(data: &[u8]) -> Result<Self> {
        const SIZE: usize = 4 + SITUATION_COUNT * 12;
        expect_magic(data, b"#AIT")?;
        let start = usize::from(u16_at(data, 0x06)?);
        let count = u32_at(data, 0x08)? as usize;
        let mut modes = Vec::new();
        for i in 0..count {
            let o = start + i * SIZE;
            check(data, o, SIZE)?;
            let mut situations = [AiSituation {
                section: -1,
                targets: -1,
                setting: -1,
            }; SITUATION_COUNT];
            for (s, situation) in situations.iter_mut().enumerate() {
                let o = o + 4 + s * 12;
                situation.section = i32_at(data, o)?;
                situation.targets = i32_at(data, o + 4)?;
                situation.setting = i32_at(data, o + 8)?;
            }
            modes.push(AiMode {
                id: i32_at(data, o)?,
                situations,
            });
        }
        Ok(Self { modes })
    }

    pub fn get(&self, id: i32) -> Option<&AiMode> {
        self.modes.iter().find(|m| m.id == id)
    }
}

/// A personality.
#[derive(Debug, Clone, PartialEq)]
pub struct AiSetting {
    pub name: String,
    /// A target up to this far away is near, in the middle, or far; farther
    /// than the last is out of reach.
    pub ranges: [f32; 3],
    /// Seconds to pause between orders, at least and at most.
    pub pause: [i32; 2],
    /// How often it recovers, guards and just guards, in percent.
    pub recovery: i16,
    pub guard: i16,
    pub just_guard: i16,
}

/// `data/battle/ai_setting_table.aig`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiSettings {
    pub settings: Vec<AiSetting>,
}

impl AiSettings {
    pub fn parse(data: &[u8]) -> Result<Self> {
        const NAMES: usize = 0x10;
        const SIZE: usize = 0x2C;
        expect_magic(data, b"#AIG")?;
        let table = NAMES + u32_at(data, 0x0C)? as usize;
        let count = u32_at(data, table)? as usize;
        let start = table + u32_at(data, table + 4)? as usize;
        let mut settings = Vec::new();
        for i in 0..count {
            let o = start + i * SIZE;
            check(data, o, SIZE)?;
            settings.push(AiSetting {
                name: cstr_at(data, NAMES + u32_at(data, o)? as usize)?,
                ranges: [
                    f32_at(data, o + 0x04)?,
                    f32_at(data, o + 0x08)?,
                    f32_at(data, o + 0x0C)?,
                ],
                pause: [i32_at(data, o + 0x14)?, i32_at(data, o + 0x18)?],
                recovery: i16_at(data, o + 0x1C)?,
                guard: i16_at(data, o + 0x1E)?,
                just_guard: i16_at(data, o + 0x20)?,
            });
        }
        Ok(Self { settings })
    }

    pub fn get(&self, index: i32) -> Option<&AiSetting> {
        self.settings.get(usize::try_from(index).ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(data: &mut [u8], at: usize, value: i32) {
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// A rule whose numbers all differ.
    fn rule(name: &[u8]) -> Vec<u8> {
        let mut r = vec![0; RULE_SIZE];
        r[..name.len()].copy_from_slice(name);
        r[0x08] = 1;
        for i in 0..14 {
            put(&mut r, 0x0C + i * 4, 10 + i as i32);
        }
        for i in 0..4 {
            put(&mut r, 0x44 + i * 4, (0.5 + i as f32).to_bits() as i32);
        }
        r[0x54..0x58].copy_from_slice(&[3, 0, 0xFF, 0xFF]);
        put(&mut r, 0x58, 24);
        put(&mut r, 0x5C, 2.5f32.to_bits() as i32);
        put(&mut r, 0x60, 26);
        r
    }

    /// Two sections: an empty one, and one with two rules.
    fn file(magic: &[u8; 4], section_size: usize, at: usize) -> Vec<u8> {
        let mut data = vec![0; 0x10 + 2 * section_size];
        data[..4].copy_from_slice(magic);
        put(&mut data, 0x08, 2);
        put(&mut data, 0x0C, 0x10);
        let rules = data.len() as i32;
        put(&mut data, 0x10 + section_size + at, 2);
        put(&mut data, 0x14 + section_size + at, rules);
        data.extend(rule(b"one"));
        data.extend(rule(b"two"));
        data
    }

    #[test]
    fn rules_of_characters_and_skills() {
        let chara = AiRules::parse(&file(b"#BAI", 24, 0x10)).unwrap();
        let skill = AiRules::parse_skill(&file(b"#BAS", 12, 4)).unwrap();
        assert_eq!(chara, skill);
        assert_eq!(chara.section(0), Some(&[][..]));
        assert_eq!((chara.section(2), chara.section(-1)), (None, None));
        let rules = chara.section(1).unwrap();
        assert_eq!((rules.len(), rules[1].name.as_str()), (2, "two"));
        let condition = |i| AiCondition {
            who: 10 + i,
            kind: 13 + i,
            value: 16 + i,
        };
        let expected = AiRule {
            name: "one".to_owned(),
            interrupts: true,
            is_disabled: false,
            conditions: [condition(0), condition(1), condition(2)],
            weight: 19,
            table: 20,
            order: 21,
            ints: [22, 23],
            floats: [0.5, 1.5, 2.5],
            pause: 3.5,
            adds: 3,
            removes: -1,
            adds_after: 24,
            cooldown: 2.5,
            cooldown_id: 26,
        };
        assert_eq!(rules[0], expected);
    }

    #[test]
    fn modes_by_their_id() {
        const SIZE: usize = 4 + SITUATION_COUNT * 12;
        let mut data = vec![0; 0x10 + 2 * SIZE];
        data[..4].copy_from_slice(b"#AIT");
        data[6] = 0x10;
        put(&mut data, 0x08, 2);
        for (i, id) in [148, 777].into_iter().enumerate() {
            let o = 0x10 + i * SIZE;
            put(&mut data, o, id);
            put(&mut data, o + 4, id + 1);
            put(&mut data, o + 8, -1);
            put(&mut data, o + 12, 58);
        }
        let modes = AiModes::parse(&data).unwrap();
        assert_eq!(modes.get(1), None);
        let first = AiSituation {
            section: 778,
            targets: -1,
            setting: 58,
        };
        assert_eq!(modes.get(777).unwrap().situations[0], first);
    }

    #[test]
    fn settings() {
        let mut data = vec![0; 0x10];
        data[..4].copy_from_slice(b"#AIG");
        data.extend(b"Default\0");
        put(&mut data, 0x0C, 8);
        let table = data.len();
        data.resize(table + 8 + 0x2C, 0);
        put(&mut data, table, 1);
        put(&mut data, table + 4, 8);
        let o = table + 8;
        for (i, range) in [4.0f32, 10.0, 20.0].into_iter().enumerate() {
            put(&mut data, o + 4 + i * 4, range.to_bits() as i32);
        }
        put(&mut data, o + 0x18, 2);
        put(&mut data, o + 0x1C, 100 | 50 << 16);
        put(&mut data, o + 0x20, 15);
        let settings = AiSettings::parse(&data).unwrap();
        assert_eq!((settings.get(1), settings.get(-1)), (None, None));
        let expected = AiSetting {
            name: "Default".to_owned(),
            ranges: [4.0, 10.0, 20.0],
            pause: [0, 2],
            recovery: 100,
            guard: 50,
            just_guard: 15,
        };
        assert_eq!(settings.get(0), Some(&expected));
    }

    #[test]
    fn cut_off_files_are_errors() {
        let file = file(b"#BAI", 24, 0x10);
        for len in 0..file.len() {
            assert!(AiRules::parse(&file[..len]).is_err());
        }
        assert!(AiModes::parse(&file).is_err() && AiSettings::parse(&file).is_err());
    }
}
