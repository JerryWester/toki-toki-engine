//! Skills that cannot be used again for a while, such as the second stage of
//! "The Power to Overcome" (`MobSkillSeal`, 0x140114f10 to 0x140115080, in the
//! decomp).
//!
//! This is not the status "sealed" ([`crate::status`]), which keeps an opponent
//! from its awoken skill.

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;

/// Super, ultimate, evasive, ki blast and awoken skill.
const SLOTS: usize = 9;
/// Until the HUD has shown that a skill works again.
const SHOWN_TICKS: u32 = 330;

/// The skills of a fighter that wait.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkillSeals {
    /// Frames of 1/60 second, by slot.
    frames_left: [f32; SLOTS],
    /// The last skill that began to work again, and the ticks since then.
    ended: Option<(usize, u32)>,
}

impl SkillSeals {
    /// `Mob::IsSkillSealed` (0x1400cfa10).
    pub fn is_sealed(&self, slot: usize) -> bool {
        self.frames_left(slot) > 0.0
    }

    pub fn frames_left(&self, slot: usize) -> f32 {
        self.frames_left.get(slot).copied().unwrap_or(0.0)
    }

    /// The slot of the skill that has just begun to work again, and for how
    /// many ticks it has.
    pub fn ended(&self) -> Option<(usize, u32)> {
        self.ended
    }

    pub(crate) fn seal(&mut self, slot: usize, seconds: f32) {
        if let Some(left) = self.frames_left.get_mut(slot) {
            *left = seconds * 60.0;
        }
    }

    /// Lets the skill work again without a word.
    pub(crate) fn release(&mut self, slot: usize) {
        if let Some(left) = self.frames_left.get_mut(slot) {
            *left = 0.0;
        }
    }
}

impl Checksum for SkillSeals {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { frames_left, ended } = self;
        frames_left.iter().for_each(|f| f.checksum(h));
        if let Some((slot, ticks)) = ended {
            (*slot as u32).checksum(h);
            ticks.checksum(h);
        }
    }
}

impl Fighter {
    /// Function 0x4a of an action: its skill cannot be used again for so long.
    pub(crate) fn seal_own_skill(&mut self, seconds: f32) {
        if let Ok(slot) = usize::try_from(self.mob_action.active_skill_slot()) {
            self.skill_seals.seal(slot, seconds);
        }
    }

    /// Counts down, which neither hitstop nor a KO stops.
    pub(crate) fn tick_skill_seals(&mut self) {
        let SkillSeals { frames_left, ended } = &mut self.skill_seals;
        *ended = ended
            .map(|(slot, ticks)| (slot, ticks + 1))
            .filter(|(_, ticks)| *ticks < SHOWN_TICKS);
        for (slot, left) in frames_left.iter_mut().enumerate() {
            if *left > 0.0 {
                *left = (*left - 1.0).max(0.0);
                if *left <= 0.0 {
                    *ended = Some((slot, 0));
                }
            }
        }
    }

    /// The name of the skill that has just begun to work again, and for how
    /// many ticks it has.
    pub fn recharged_skill(&self) -> Option<(&str, u32)> {
        let (slot, ticks) = self.skill_seals.ended()?;
        let skill = self.mob_action.bac().skill_info.get(slot)?.as_ref()?;
        Some((&skill.name, ticks))
    }
}
