//! Effects of a Super Soul that work on others than its owner: the opponent it
//! is about, all enemies, everyone or its allies. They end with their time or
//! their condition, or never.

use std::sync::Arc;

use toki_formats::chara_stats::CharaStats;
use toki_formats::power_up::{StatBonus, effect_kind};
use toki_formats::super_soul::{SoulEffect, SuperSoul, condition, target};

use crate::BattleWorld;
use crate::buffs::hash_stats;
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::status::limits_of;
use crate::super_soul::{gain_per_frame, is_held};

/// What the Super Souls of others do to a fighter.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Imposed {
    /// The fighter's stats without any changes.
    pub base: CharaStats,
    effects: Vec<ImposedEffect>,
}

#[derive(Debug, Clone, PartialEq)]
struct ImposedEffect {
    /// Whose soul it is, and which of its effects.
    from: usize,
    soul: Arc<SuperSoul>,
    index: usize,
    /// More than 1 if it stacks.
    count: u32,
    /// Of an effect with a time.
    frames_left: f32,
}

impl ImposedEffect {
    fn effect(&self) -> &SoulEffect {
        &self.soul.effects[self.index]
    }
}

impl Imposed {
    pub(crate) fn active_kinds(&self) -> impl Iterator<Item = i32> {
        self.effects.iter().map(|e| e.effect().kind)
    }

    pub(crate) fn bonus(&self) -> StatBonus {
        self.effects
            .iter()
            .flat_map(|e| (0..e.count).map(|_| e.effect().bonus))
            .fold(StatBonus::ZERO, |sum, bonus| sum.plus(bonus))
    }
}

/// Whether the effect works on others. Some do on the owner as well.
pub(crate) fn is_on_others(effect: &SoulEffect) -> bool {
    matches!(
        effect.target,
        target::ENEMIES
            | target::OTHERS
            | target::EVERYONE
            | target::OPPONENT
            | target::ENEMY
            | target::ALLIES
    )
}

/// Whether the sim does all that the effect should do to others.
pub(crate) fn supports(effect: &SoulEffect) -> bool {
    use effect_kind::*;
    let can_start = effect.condition != condition::ALWAYS;
    let has_kind = match effect.kind {
        0..=6
        | KI_AND_STAMINA
        | KI_AND_STAMINA_SHARE
        | ALL_GAUGES
        | GUARD_BREAK_TIME
        | HEALTH_ONCE..=STAMINA_SHARE_ONCE
        | PARALYSIS_TIME => true,
        NO_GUARD | NO_SUPERS..=NO_SKILLS | NO_AWOKEN => true,
        // Their amounts would be a time and a factor. No soul has any.
        SLOW | POISON | POISON_HIT => effect.amounts[..2] == [0.0; 2],
        _ => false,
    };
    can_start && has_kind
}

/// Gives something for each frame of its time or as long as its condition is
/// so, or only once if it has neither.
fn is_each_frame(effect: &SoulEffect) -> bool {
    let lasts = is_held(effect.condition) || effect.frames.is_some_and(|f| f >= 1.0);
    gain_per_frame(effect, [0.0; 3]).is_some() && lasts
}

impl Fighter {
    /// The health, ki and stamina that such an effect gives at once or in a
    /// frame.
    fn gain_of(&self, effect: &SoulEffect) -> [f32; 3] {
        use effect_kind::*;
        let amount = effect.amount();
        match effect.kind {
            HEALTH_ONCE => [amount, 0.0, 0.0],
            HEALTH_SHARE_ONCE => [amount * self.max_health, 0.0, 0.0],
            KI_ONCE => [0.0, amount, 0.0],
            KI_SHARE_ONCE => [0.0, amount * self.max_ki, 0.0],
            STAMINA_ONCE => [0.0, 0.0, amount],
            STAMINA_SHARE_ONCE => [0.0, 0.0, amount * self.max_stamina],
            _ => gain_per_frame(effect, [self.max_health, self.max_ki, self.max_stamina])
                .unwrap_or_default(),
        }
    }

    /// An effect of the soul of fighter `from` starts on this one.
    fn impose(&mut self, from: usize, soul: &Arc<SuperSoul>, index: usize) {
        if self.stats.ko {
            return;
        }
        let effect = &soul.effects[index];
        if !is_each_frame(effect) {
            self.gain(self.gain_of(effect));
        }
        match effect.kind {
            effect_kind::GUARD_BREAK_TIME => self.stats.stamina_break_extra += effect.amount(),
            effect_kind::SLOW => self.slow_down(),
            effect_kind::POISON | effect_kind::POISON_HIT => self.poison(),
            effect_kind::PARALYSIS_TIME => self.statuses.paralysis_extra = effect.amount(),
            _ => {}
        }
        let has_limits = limits_of(effect.kind) != (0, 0);
        if effect.bonus == StatBonus::ZERO && !is_each_frame(effect) && !has_limits {
            return;
        }
        let base = self.base_stats();
        let imposed = self.imposed.get_or_insert_with(|| {
            Box::new(Imposed {
                base,
                effects: Vec::new(),
            })
        });
        let frames_left = effect.frames.unwrap_or(0.0);
        let mut effects = imposed.effects.iter_mut();
        if let Some(same) = effects.find(|e| (e.from, e.index) == (from, index)) {
            same.frames_left = frames_left;
            same.count += u32::from(effect.stacks);
        } else {
            imposed.effects.push(ImposedEffect {
                from,
                soul: Arc::clone(soul),
                index,
                count: 1,
                frames_left,
            });
        }
        self.apply_bonuses(&base);
    }

    /// The condition of an effect of fighter `from` is over.
    fn stop_imposed(&mut self, from: usize, index: usize) {
        let Some(imposed) = &mut self.imposed else {
            return;
        };
        let before = imposed.effects.len();
        imposed
            .effects
            .retain(|e| (e.from, e.index) != (from, index));
        let (base, left) = (imposed.base, imposed.effects.len());
        if left == 0 {
            self.imposed = None;
        }
        if left < before {
            self.apply_bonuses(&base);
        }
    }

    pub(crate) fn tick_imposed(&mut self) {
        let Some(mut imposed) = self.imposed.take() else {
            return;
        };
        for e in &imposed.effects {
            if is_each_frame(e.effect()) && !self.stats.ko {
                let gains = self.gain_of(e.effect());
                self.gain(gains.map(|g| g * e.count as f32));
            }
        }
        let before = imposed.effects.len();
        imposed.effects.retain_mut(|e| {
            e.frames_left -= 1.0;
            e.effect().frames.is_none() || e.frames_left > 0.0
        });
        let (base, left) = (imposed.base, imposed.effects.len());
        self.imposed = (left > 0).then_some(imposed);
        if left < before {
            self.apply_bonuses(&base);
        }
    }
}

impl BattleWorld {
    /// Starts what the soul of fighter `from` does to others. `opponent` is who
    /// the event was about; otherwise it is the target.
    pub(crate) fn impose_souls(&mut self, from: usize, opponent: Option<usize>) {
        let Some((soul, starting, stopping)) = self.fighters[from].take_imposing() else {
            return;
        };
        for index in stopping {
            for other in &mut self.fighters {
                other.stop_imposed(from, index);
            }
        }
        let opponent = opponent.or_else(|| self.lock_target_of(from));
        let team = self.fighters[from].team;
        for index in starting {
            for (i, other) in self.fighters.iter_mut().enumerate() {
                let is_meant = match soul.effects[index].target {
                    target::ENEMIES => other.team != team,
                    target::ALLIES => i != from && other.team == team,
                    target::OTHERS | target::EVERYONE => i != from,
                    _ => Some(i) == opponent,
                };
                if is_meant && !other.is_away() {
                    other.impose(from, &soul, index);
                }
            }
        }
    }
}

impl Checksum for Imposed {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { base, effects } = self;
        hash_stats(base, h);
        for e in effects {
            let ImposedEffect {
                from,
                soul,
                index,
                count,
                frames_left,
            } = e;
            from.checksum(h);
            soul.id.checksum(h);
            index.checksum(h);
            count.checksum(h);
            frames_left.checksum(h);
        }
    }
}
