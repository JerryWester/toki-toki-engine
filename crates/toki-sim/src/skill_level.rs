//! Levels that skills gain within a battle (`Mob::AddSkillLevel`), such as the
//! "Power of Time" of the Supreme Kai of Time.
//!
//! Function 0x4e of an action and item type 10 of a shot raise or clear the
//! level of any skill, by its number. A command can ask for the level of its
//! own skill ([`extra_flags::LEVEL`]), so one skill has several commands, the
//! strongest first.

use std::collections::BTreeMap;

use toki_formats::bcm::BcmEntry;
use toki_formats::bcm::extra_flags;

use crate::checksum::{Checksum, StateHasher};
use crate::mob_action::SkillInfo;

/// A change of a level that an action or a shot asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LevelChange {
    pub number: i32,
    pub category: i32,
    /// Nothing clears the level.
    pub amount: Option<i32>,
}

/// The levels of a fighter's skills (`Mob +0x6678`), by number and category.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillLevels(BTreeMap<(i32, i32), i32>);

impl SkillLevels {
    pub(crate) fn change(&mut self, change: LevelChange) {
        let level = self.0.entry((change.number, change.category)).or_default();
        *level = change.amount.map_or(0, |n| level.saturating_add(n).max(0));
    }

    /// `MobGetSkillLevel` (0x1400c97e0).
    pub fn of(&self, skill: &SkillInfo) -> i32 {
        let key = (skill.number, skill.category);
        self.0.get(&key).copied().unwrap_or(0)
    }

    /// Whether `skill` has the level that its command `entry` asks for.
    pub(crate) fn allow(&self, entry: &BcmEntry, skill: Option<&SkillInfo>) -> bool {
        entry.extra_flags & extra_flags::LEVEL == 0
            || i32::from(entry.level) <= skill.map_or(0, |s| self.of(s))
    }

    /// The clocks of Temporal Holy Ray that have to be set before pressing the
    /// button again fires them all.
    pub(crate) fn clocks(&self, skill: Option<&SkillInfo>) -> usize {
        match skill.map_or(0, |s| self.of(s)) {
            ..=3 => 1,
            4..=7 => 2,
            8.. => 3,
        }
    }
}

impl Checksum for SkillLevels {
    fn checksum(&self, h: &mut StateHasher) {
        for (&(number, category), level) in &self.0 {
            number.checksum(h);
            category.checksum(h);
            level.checksum(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(number: i32, category: i32) -> SkillInfo {
        SkillInfo {
            number,
            category,
            ..SkillInfo::default()
        }
    }

    fn add(levels: &mut SkillLevels, amount: i32) {
        levels.change(LevelChange {
            number: 1121,
            category: 0,
            amount: Some(amount),
        });
    }

    #[test]
    fn levels_add_up_and_never_go_below_zero() {
        let mut levels = SkillLevels::default();
        let ray = skill(1121, 0);
        assert_eq!(levels.of(&ray), 0);
        add(&mut levels, 3);
        add(&mut levels, 2);
        assert_eq!(levels.of(&ray), 5);
        // The ultimate of the same number has a level of its own.
        assert_eq!(levels.of(&skill(1121, 1)), 0);
        add(&mut levels, -9);
        assert_eq!(levels.of(&ray), 0);
        add(&mut levels, 1);
        levels.change(LevelChange {
            number: 1121,
            category: 0,
            amount: None,
        });
        assert_eq!(levels.of(&ray), 0);
    }

    #[test]
    fn more_clocks_fit_at_higher_levels() {
        let mut levels = SkillLevels::default();
        let ray = skill(1121, 0);
        let mut counts = Vec::new();
        for _ in 0..=8 {
            counts.push(levels.clocks(Some(&ray)));
            add(&mut levels, 1);
        }
        assert_eq!(counts, [1, 1, 1, 1, 2, 2, 2, 2, 3]);
    }
}
