//! Buffs: the power-ups that skills such as the fighting poses give for a
//! while (`toki_formats::power_up`). The decomp does not have most of this,
//! so the rules come from `DBXV2.exe`.
//!
//! The game has room for one timed power-up, with one timer. A new one takes
//! the place of the last, whose stats and effect on screen end. But what the
//! last one's items do, such as armour, goes on until the timer runs out, and
//! that is now the new one's timer. So "Fighting Pose K" followed by "Do or
//! Die" gives super armour for the 20 seconds of "Do or Die".
//!
//! Transformations ([`crate::forms`]) add to the same sum of stats, in a row of
//! their own that this timer does not end. Super Souls ([`crate::super_soul`])
//! do too.

use toki_formats::chara_stats::CharaStats;
use toki_formats::power_up::{ALWAYS, ITEM_COUNT, ItemEffect, PowerUp, StatBonus, effect_kind};
use toki_formats::super_soul::condition;

use crate::checksum::{Checksum, StateHasher};
use crate::damage::invuln_type;
use crate::fighter::Fighter;

/// What an item's effect does, besides its stats.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ActiveEffect {
    item: u16,
    /// See [`effect_kind`].
    kind: i32,
    /// Only of the kinds that count something.
    counts: Option<Amount>,
    when: When,
    /// How much more damage ultimates do, by [`ItemEffect::values`].
    damage: Option<[[f32; 6]; 2]>,
}

/// When an effect works.
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Always,
    /// During these ultimates, as in [`ItemEffect::values`].
    Ultimate([f32; 6]),
    /// At this health in percent or less, see
    /// [`condition::HEALTH_LOW_AND_FREE`].
    LowAndFree(f32),
}

impl When {
    /// `None` for those that are left out.
    fn of(effect: &ItemEffect) -> Option<Self> {
        match effect.condition {
            ALWAYS => Some(Self::Always),
            condition::DURING_ULTIMATE => Some(Self::Ultimate(effect.values)),
            condition::HEALTH_LOW_AND_FREE => Some(Self::LowAndFree(effect.values[0])),
            _ => None,
        }
    }

    fn is_now(&self, moment: &Moment) -> bool {
        match self {
            Self::Always => true,
            Self::Ultimate(values) => moment.ultimate.is_some_and(|n| names(values, n)),
            Self::LowAndFree(most) => moment.free_health.is_some_and(|h| h <= *most),
        }
    }
}

/// What a fighter is doing, as far as effects ask.
#[derive(Debug, Clone, Copy, Default)]
struct Moment {
    /// The number of the ultimate that it uses.
    ultimate: Option<i32>,
    /// Its health in percent, if it neither acts nor reels from a blow.
    free_health: Option<f32>,
}

/// Whether the values are about the skill of this number.
fn names(values: &[f32; 6], number: i32) -> bool {
    values.iter().all(|v| *v < 0.0) || values.iter().any(|v| *v as i32 == number)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Amount {
    amount: f32,
    /// How often it still works, or -1 for no end.
    times: i32,
}

impl Amount {
    fn of(kind: i32, amount: f32, times: i32) -> Option<Self> {
        use effect_kind::*;
        let counts = matches!(kind, HEALTH | KI | STAMINA | STAMINA_COST);
        (counts && times != 0).then_some(Self { amount, times })
    }
}

/// The kinds and amounts of an effect: that of all gauges is one for each.
fn parts_of(effect: &ItemEffect) -> impl Iterator<Item = (i32, f32)> {
    use effect_kind::*;
    let parts = if effect.kind == ALL_GAUGES {
        let [health, _, ki, _, stamina, _] = effect.amounts;
        [(HEALTH, health), (KI, ki), (STAMINA, stamina)].map(|p| (p.1 != 0.0).then_some(p))
    } else {
        [Some((effect.kind, effect.amount)), None, None]
    };
    parts.into_iter().flatten()
}

/// What the items of power-ups do to a fighter.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ItemEffects {
    /// The stats of the items, by their place in the power-up.
    bonus: [StatBonus; ITEM_COUNT],
    effects: Vec<ActiveEffect>,
}

/// The timed buffs of a fighter that has any.
#[derive(Debug, Clone, PartialEq)]
pub struct Buffs {
    /// The fighter's stats without any changes.
    pub(crate) base: CharaStats,
    /// The power-up that the last skill gave.
    id: i32,
    vfx: Option<u32>,
    bonus: StatBonus,
    /// Until everything here ends.
    frames_left: f32,
    items: ItemEffects,
}

impl Buffs {
    /// Frames of 1/60 second until the buffs end.
    pub fn frames_left(&self) -> f32 {
        self.frames_left
    }

    /// The last power-up.
    pub fn id(&self) -> i32 {
        self.id
    }

    /// The effect of `BTL_CMN` that shows on the fighter.
    pub fn vfx(&self) -> Option<u32> {
        self.vfx
    }

    fn bonus(&self) -> StatBonus {
        self.bonus.plus(self.items.bonus())
    }
}

impl ItemEffects {
    pub(crate) fn new() -> Self {
        Self {
            bonus: [StatBonus::ZERO; ITEM_COUNT],
            effects: Vec::new(),
        }
    }

    pub(crate) fn bonus(&self) -> StatBonus {
        let [first, second] = self.bonus;
        first.plus(second)
    }

    pub(crate) fn add(&mut self, power_up: &PowerUp) {
        for (place, item) in power_up.items.iter().enumerate() {
            let Some(item) = item else { continue };
            self.bonus[place] = StatBonus::ZERO;
            self.effects.retain(|e| e.item != item.id);
            for effect in item.effects.iter().flatten() {
                self.bonus[place] = self.bonus[place].plus(effect.bonus);
                if armor_of(effect.kind).is_some() {
                    self.effects.retain(|e| armor_of(e.kind).is_none());
                }
                let Some(when) = When::of(effect).filter(|_| effect.kind != 0) else {
                    continue;
                };
                self.effects.extend(parts_of(effect).map(|(kind, amount)| {
                    ActiveEffect {
                        item: item.id,
                        kind,
                        counts: Amount::of(kind, amount, effect.times),
                        when,
                        damage: (kind == effect_kind::ULTIMATE_DAMAGE)
                            .then_some([effect.values, effect.amounts]),
                    }
                }));
            }
        }
    }

    /// The factor on the stamina that commands cost (0x14004dfc0).
    fn stamina_cost(&self) -> f32 {
        let factors = self
            .effects
            .iter()
            .filter(|e| e.kind == effect_kind::STAMINA_COST);
        factors
            .filter_map(|e| e.counts)
            .fold(1.0, |all, c| all * c.amount)
    }

    /// The kinds of the effects that work all the time.
    fn kinds(&self) -> impl Iterator<Item = i32> {
        (self.effects.iter())
            .filter(|e| e.when == When::Always)
            .map(|e| e.kind)
    }

    /// How much more damage the ultimate of this number does (0x1400626d0).
    fn ultimate_damage(&self, number: Option<i32>) -> f32 {
        let all = self.effects.iter().filter_map(|e| e.damage);
        all.flat_map(|[values, amounts]| values.into_iter().zip(amounts))
            .filter(|(value, _)| *value < 0.0 || Some(*value as i32) == number)
            .map(|(_, amount)| amount)
            .sum()
    }

    /// Health, ki and stamina to give in this frame.
    fn tick(&mut self, moment: &Moment) -> [f32; 3] {
        let mut gains = [0.0; 3];
        for effect in &mut self.effects {
            let gauge = match effect.kind {
                effect_kind::HEALTH => 0,
                effect_kind::KI => 1,
                effect_kind::STAMINA => 2,
                _ => continue,
            };
            if !effect.when.is_now(moment) {
                continue;
            }
            let Some(counts) = &mut effect.counts else {
                continue;
            };
            gains[gauge] += counts.amount;
            if counts.times > 0 {
                counts.times -= 1;
                if counts.times == 0 {
                    effect.counts = None;
                }
            }
        }
        gains
    }

    pub(crate) fn armor(&self) -> Option<i16> {
        self.effects.iter().find_map(|e| armor_of(e.kind))
    }
}

/// The armour of an item's effect, as a kind of an action's (BAC type 0x03).
pub(crate) fn armor_of(kind: i32) -> Option<i16> {
    match kind {
        effect_kind::SUPER_ARMOR => Some(invuln_type::SUPER_ARMOR),
        effect_kind::UNBREAKABLE_ARMOR | effect_kind::HOLDS_HITS => {
            Some(invuln_type::UNBREAKABLE_ARMOR)
        }
        effect_kind::STAMINA_ARMOR => Some(invuln_type::STAMINA_ARMOR),
        _ => None,
    }
}

impl Fighter {
    /// The buffs, if there are any.
    pub fn buffs(&self) -> Option<&Buffs> {
        self.buffs.as_deref()
    }

    /// The armour that a buff, a transformation or the Super Soul gives.
    pub(crate) fn effect_armor(&self) -> Option<i16> {
        let buff = self.buffs().and_then(|b| b.items.armor());
        buff.or_else(|| self.form().and_then(|f| f.items.armor()))
            .or_else(|| self.super_soul().and_then(|s| s.armor()))
    }

    /// `Mob::vf77`: the kind of armour that answers hits, from the playing
    /// action or from a buff, whichever is stronger.
    pub fn armor(&self) -> Option<i16> {
        use invuln_type::*;
        let own = self.mob_action.active_invulnerability();
        let buff = self.effect_armor();
        let broken = self.stats.is_stamina_broken();
        let keeps_own = match buff {
            Some(SUPER_ARMOR) => {
                matches!(
                    own,
                    Some(FULL | UNBREAKABLE_ARMOR | UNBREAKABLE_ARMOR_EXT | ABSORB)
                )
            }
            Some(UNBREAKABLE_ARMOR) => own == Some(FULL),
            Some(STAMINA_ARMOR) if !broken => matches!(
                own,
                Some(
                    FULL | SUPER_ARMOR
                        | SUPER_ARMOR_EXT
                        | UNBREAKABLE_ARMOR
                        | UNBREAKABLE_ARMOR_EXT
                        | ABSORB
                )
            ),
            _ => true,
        };
        let armor = if keeps_own { own } else { buff };
        // A barrier gives way to all others.
        armor.or_else(|| self.statuses.barrier.map(|_| BARRIER))
    }

    /// Starts the power-up `id` for as long as it lasts (0x1400687b0 and what
    /// follows from it). Those of transformations, which have no time, start
    /// with [`Self::transform`].
    pub(crate) fn start_power_up(&mut self, id: i32) {
        let bac = self.mob_action.bac();
        let Some(all) = bac.power_ups.clone() else {
            return;
        };
        let Some(power_up) = all.get(id).filter(|p| p.frames > 0.0) else {
            return;
        };
        self.apply_power_up(power_up);
        self.powered_up = true;
        self.soul_event(condition::REINFORCEMENT, None);
    }

    fn apply_power_up(&mut self, power_up: &PowerUp) {
        let mut buffs = self.buffs.take().unwrap_or_else(|| {
            Box::new(Buffs {
                base: self.base_stats(),
                id: power_up.id,
                vfx: None,
                bonus: StatBonus::ZERO,
                frames_left: 0.0,
                items: ItemEffects::new(),
            })
        });
        buffs.id = power_up.id;
        buffs.vfx = power_up.vfx;
        buffs.bonus = power_up.bonus;
        buffs.frames_left = power_up.frames * self.stats.buff_time;
        buffs.items.add(power_up);
        let base = buffs.base;
        self.buffs = Some(buffs);
        self.apply_bonuses(&base);
    }

    /// A buff that changes nothing but the HUD, for pictures of it.
    pub fn start_test_buff(&mut self) {
        let power_up = PowerUp {
            id: 0,
            vfx: None,
            items: [None, None],
            bonus: StatBonus::ZERO,
            frames: 1200.0,
        };
        self.apply_power_up(&power_up);
    }

    /// Counts the buffs' time down (0x14006de90). Hitstop and a KO do not
    /// stop it.
    pub(crate) fn tick_buffs(&mut self) {
        let Some(buffs) = &mut self.buffs else { return };
        buffs.frames_left -= 1.0;
        // 0x140061cbe.
        if buffs.items.kinds().any(|k| k == effect_kind::ENDS_POWER_UP) {
            buffs.frames_left = 0.0;
        }
        if buffs.frames_left <= 0.0 {
            let base = buffs.base;
            self.buffs = None;
            self.apply_bonuses(&base);
        }
    }

    /// What items give or take in each frame, such as the stamina of Kaioken
    /// (0x140060350 and what it calls). Hitstop does not stop it. It cannot KO.
    pub(crate) fn tick_items(&mut self) {
        if self.stats.ko {
            return;
        }
        let moment = Moment {
            ultimate: self.ultimate_in_use(),
            free_health: (self.is_plain_move() && self.max_health > 0.0)
                .then(|| self.health / self.max_health * 100.0),
        };
        let mut gains = [0.0; 3];
        let buffs = self.buffs.as_mut().map(|b| &mut b.items);
        let form = self.form.as_mut().map(|f| &mut f.items);
        for items in buffs.into_iter().chain(form) {
            for (sum, gain) in gains.iter_mut().zip(items.tick(&moment)) {
                *sum += gain;
            }
        }
        self.gain(gains);
    }

    /// The kinds of what the items of the timed power-up and of the
    /// transformation do now.
    pub(crate) fn item_kinds(&self) -> impl Iterator<Item = i32> {
        let buffs = self.buffs().map(|b| &b.items);
        let form = self.form().map(|f| &f.items);
        buffs.into_iter().chain(form).flat_map(ItemEffects::kinds)
    }

    pub(crate) fn item_ultimate_damage(&self, number: Option<i32>) -> f32 {
        let buffs = self.buffs().map(|b| &b.items);
        let form = self.form().map(|f| &f.items);
        (buffs.into_iter().chain(form))
            .map(|items| items.ultimate_damage(number))
            .sum()
    }

    /// Whether the timed power-up makes the fighter keep its target.
    pub(crate) fn is_to_keep_target(&self) -> bool {
        (self.buffs()).is_some_and(|b| b.items.kinds().any(|k| k == effect_kind::TAUNT))
    }

    /// Ends the timed power-up with the next tick (0x14006e008).
    pub(crate) fn end_power_up(&mut self) {
        if let Some(buffs) = &mut self.buffs {
            buffs.frames_left = 0.0;
        }
    }

    /// Gives or takes health, ki and stamina without a KO.
    pub(crate) fn gain(&mut self, [health, ki, stamina]: [f32; 3]) {
        if health != 0.0 {
            self.health = (self.health + health).min(self.max_health).max(1.0);
        }
        if ki != 0.0 {
            self.ki = (self.ki + ki).min(self.max_ki).max(0.0);
        }
        if stamina != 0.0 {
            self.stamina = (self.stamina + stamina).min(self.max_stamina).max(0.0);
        }
    }

    /// The factor on the stamina that commands cost.
    pub(crate) fn stamina_cost_rate(&self) -> f32 {
        let buffs = self.buffs().map_or(1.0, |b| b.items.stamina_cost());
        let form = self.form().map_or(1.0, |f| f.items.stamina_cost());
        buffs * form * self.super_soul().map_or(1.0, |s| s.stamina_cost())
    }

    /// The stats without buffs, transformations and the Super Soul.
    pub(crate) fn base_stats(&self) -> CharaStats {
        let buffs = self.buffs().map(|b| b.base);
        buffs
            .or_else(|| self.form().map(|f| f.base))
            .or_else(|| self.super_soul().map(|s| s.base))
            .or_else(|| self.imposed.as_ref().map(|i| i.base))
            .unwrap_or_else(|| self.chara_stats())
    }

    /// The fighter is another character from now on. [`Self::apply_bonuses`]
    /// has to follow.
    pub(crate) fn set_base_stats(&mut self, base: CharaStats) {
        if let Some(buffs) = &mut self.buffs {
            buffs.base = base;
        }
        if let Some(form) = &mut self.form {
            form.base = base;
        }
        if let Some(soul) = &mut self.super_soul {
            soul.base = base;
        }
        if let Some(imposed) = &mut self.imposed {
            imposed.base = base;
        }
        if self.buffs.is_none() && self.form.is_none() {
            self.change_stats(&base);
        }
    }

    /// Works the stats out again from those of the character (0x140057b20).
    pub(crate) fn apply_bonuses(&mut self, base: &CharaStats) {
        let buffs = self.buffs().map_or(StatBonus::ZERO, Buffs::bonus);
        let form = self.form().map_or(StatBonus::ZERO, |f| f.bonus());
        let soul = self.super_soul().map_or(StatBonus::ZERO, |s| s.bonus());
        let imposed = self.imposed.as_ref().map_or(StatBonus::ZERO, |i| i.bonus());
        let sum = buffs.plus(form).plus(soul).plus(imposed);
        self.change_stats(&base.with_bonus(sum));
    }

    /// The stats that the fighter has now.
    pub(crate) fn chara_stats(&self) -> CharaStats {
        let s = &self.stats;
        CharaStats {
            health: self.max_health,
            ki: self.max_ki,
            ki_gain: s.ki_gain_rate,
            stamina: self.max_stamina,
            stamina_recovery_move: s.stamina_regen_move,
            stamina_recovery_air: s.stamina_regen_air_idle,
            stamina_recovery_ground: s.stamina_regen_ground_idle,
            stamina_attack: s.stamina_attack_scale,
            stamina_defence: s.stamina_defense_scale,
            attack: s.attack_scale,
            defence: s.defense_scale,
            ground_speed: s.ground_speed,
            air_speed: s.air_speed,
            boost_speed: s.boost_speed,
            boost_start_speed: s.boost_start_speed,
            stamina_break: s.break_base_seconds,
            buff_time: s.buff_time,
            revive_health: s.revive_health,
            revive_energy: s.revive_energy,
            revive_speed: s.revive_speed,
            assist: s.assist,
        }
    }

    /// New stats in the middle of a battle: the gauges stay as they are, up
    /// to their new ends.
    fn change_stats(&mut self, stats: &CharaStats) {
        self.max_health = stats.health;
        self.health = self.health.min(stats.health);
        self.max_ki = stats.ki;
        self.ki = self.ki.min(stats.ki);
        self.max_stamina = stats.stamina;
        self.stamina = self.stamina.min(stats.stamina);
        let setting = self.stats.break_setting;
        self.stats.set_chara(stats, &setting);
    }
}

impl Checksum for Buffs {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            base,
            id,
            vfx,
            bonus,
            frames_left,
            items,
        } = self;
        hash_stats(base, h);
        id.checksum(h);
        vfx.checksum(h);
        hash_stats(bonus, h);
        frames_left.checksum(h);
        items.checksum(h);
    }
}

impl Checksum for ItemEffects {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { bonus, effects } = self;
        for bonus in bonus {
            hash_stats(bonus, h);
        }
        effects.len().checksum(h);
        for ActiveEffect {
            item,
            kind,
            counts,
            when,
            damage,
        } in effects
        {
            item.checksum(h);
            kind.checksum(h);
            // Not there for the others, as in older recordings.
            if let Some(Amount { amount, times }) = counts {
                amount.checksum(h);
                times.checksum(h);
            }
            match when {
                When::Always => {}
                When::Ultimate(values) => values.iter().for_each(|n| n.checksum(h)),
                When::LowAndFree(most) => most.checksum(h),
            }
            let numbers = damage.iter().flatten().flatten();
            numbers.for_each(|n| n.checksum(h));
        }
    }
}

pub(crate) fn hash_stats(stats: &CharaStats, h: &mut StateHasher) {
    let CharaStats {
        health,
        ki,
        ki_gain,
        stamina,
        stamina_recovery_move,
        stamina_recovery_air,
        stamina_recovery_ground,
        stamina_attack,
        stamina_defence,
        attack,
        defence,
        ground_speed,
        air_speed,
        boost_speed,
        boost_start_speed,
        stamina_break,
        buff_time,
        revive_health,
        revive_energy,
        revive_speed,
        // The same in every form.
        assist: _,
    } = stats;
    health.checksum(h);
    ki.checksum(h);
    ki_gain.checksum(h);
    stamina.checksum(h);
    stamina_recovery_move.checksum(h);
    stamina_recovery_air.checksum(h);
    stamina_recovery_ground.checksum(h);
    stamina_attack.checksum(h);
    stamina_defence.checksum(h);
    for rates in [attack, defence] {
        rates.basic_melee.checksum(h);
        rates.basic_ki_blast.checksum(h);
        rates.strike_super.checksum(h);
        rates.ki_blast_super.checksum(h);
    }
    ground_speed.checksum(h);
    air_speed.checksum(h);
    boost_speed.checksum(h);
    boost_start_speed.checksum(h);
    stamina_break.checksum(h);
    buff_time.checksum(h);
    revive_health.checksum(h);
    revive_energy.checksum(h);
    revive_speed.checksum(h);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bac::{BacFunction, BacItemHeader, BacTypeItems};
    use toki_formats::bdm::damage_type;
    use toki_formats::chara_stats::HitRates;
    use toki_formats::power_up::{ItemEffect, PowerUpItem, PowerUps};

    use super::*;
    use crate::damage::tests::{build_bdm, combat_world, write_sub};
    use crate::hit::{BdmBank, HitResult, ShotHit};
    use crate::mob_action::{BacSet, SkillInfo, functions, slot};
    use crate::mob_state::MobStateId;
    use crate::scenario::demo_bac;
    use crate::shot::ShotBank;
    use crate::{BattleWorld, PlayerInput, Simulation};

    const POSE_K: i32 = 12;
    const DO_OR_DIE: i32 = 7;
    const STAMINA_POSE: i32 = 16;
    const TRANSFORMATION: i32 = 30;
    const CURE_POSE: i32 = 5;
    const GUARD_POSE: i32 = 15;
    const KEEP_TARGET: i32 = 18;
    const NO_SKILLS: i32 = 20;
    const DODGE: i32 = 24;
    const ULTIMATES: i32 = 26;
    const END: i32 = 37;
    /// Attacks of the demo character, and what they are made to do here.
    const HIT: i32 = 20;
    const STAMINA_BREAK: i32 = 10;
    const GRAB: i32 = 12;
    const DAMAGE: f32 = 100.0;

    fn damage_taken(share: f32) -> StatBonus {
        StatBonus {
            defence: HitRates {
                basic_melee: share,
                ..HitRates::ZERO
            },
            ..StatBonus::ZERO
        }
    }

    fn power_ups() -> PowerUps {
        let row = |id, frames, bonus, kind: Option<(u16, i32)>| PowerUp {
            id,
            vfx: Some(934),
            items: [
                kind.map(|(id, kind)| PowerUpItem {
                    id,
                    effects: [
                        Some(ItemEffect {
                            kind,
                            condition: ALWAYS,
                            times: -1,
                            amount: 0.0,
                            values: [-1.0; 6],
                            amounts: [0.0, 0.1, 0.0, 0.0, 0.0, 0.0],
                            bonus: StatBonus::ZERO,
                        }),
                        None,
                        None,
                    ],
                }),
                None,
            ],
            bonus,
            frames,
        };
        let plain = |id, item, kind| row(id, 600.0, StatBonus::ZERO, Some((item, kind)));
        PowerUps {
            rows: vec![
                row(POSE_K, 480.0, damage_taken(0.5), Some((207, 18))),
                row(DO_OR_DIE, 1200.0, damage_taken(-0.1), None),
                row(STAMINA_POSE, 600.0, StatBonus::ZERO, Some((211, 20))),
                row(TRANSFORMATION, 0.0, damage_taken(-0.5), None),
                plain(CURE_POSE, 206, 34),
                plain(GUARD_POSE, 208, 16),
                plain(KEEP_TARGET, 209, 47),
                plain(NO_SKILLS, 210, 24),
                plain(DODGE, 221, 90),
                plain(ULTIMATES, 222, 62),
                plain(END, 224, 94),
            ],
        }
    }

    /// Two fighters in reach of each other, the second with "Fighting Pose K"
    /// as super 1 and "Do or Die" as super 2.
    fn world() -> BattleWorld {
        let bdm = build_bdm(64, |id, _, raw| {
            let kind = match id as i32 {
                STAMINA_BREAK => damage_type::GUARD_BREAK,
                GRAB => damage_type::GRAB,
                _ => damage_type::NORMAL,
            };
            write_sub(
                raw,
                kind,
                DAMAGE as u16,
                0,
                0.0,
                0.0,
                0,
                0,
                [0.0; 3],
                0.0,
                0,
            );
        });
        let mut w = combat_world(bdm, |_| {});
        let mut set = BacSet::clone(w.fighters[1].mob_action.bac());
        set.power_ups = Some(Arc::new(power_ups()));
        for (i, id) in [POSE_K, DO_OR_DIE].into_iter().enumerate() {
            let mut bac = demo_bac();
            let types = &mut bac.entries[0].types;
            types.retain(|t| !matches!(t, BacTypeItems::Hitbox(_)));
            types.push(BacTypeItems::Function(vec![BacFunction {
                hdr: BacItemHeader {
                    start_time: 3,
                    duration: 1,
                    unk04: 0,
                    cond_flags: 0,
                },
                func_type: 0x1b,
                unk0a: 0,
                params: [0.0; 5],
            }]));
            set.slots[slot::SKILL0 + i] = Some(bac);
            set.skill_info[i] = Some(SkillInfo {
                power_up: Some(id),
                ..Default::default()
            });
        }
        w.fighters[1].set_bac(Arc::new(set));
        w
    }

    fn wait(w: &mut BattleWorld, ticks: u32) {
        for _ in 0..ticks {
            w.step(&[PlayerInput::default(); 2]);
        }
    }

    /// Has the second fighter use its super until the buff starts.
    fn use_super(w: &mut BattleWorld, index: usize) {
        let action = w.fighters[1].mob_action.bac().base_ids[slot::SKILL0 + index];
        w.fighters[1].enter_skill(action, &Default::default());
        let id = [POSE_K, DO_OR_DIE][index];
        let frames = [480.0, 1200.0][index];
        for _ in 0..10 {
            wait(w, 1);
            let buffs = w.fighters[1].buffs();
            if buffs.is_some_and(|b| b.id() == id && b.frames_left() == frames) {
                return;
            }
        }
        panic!("super {index} gave no buff");
    }

    /// Has the first fighter attack, and returns the health it took and
    /// whether the second one was thrown out of what it did.
    fn attack(w: &mut BattleWorld, action: i32) -> (f32, bool) {
        let victim = &mut w.fighters[1];
        victim.damage.invincible_frames = 0.0;
        let health = victim.health;
        w.fighters[0].enter_skill(action, &Default::default());
        let mut reacted = false;
        let mut hits = 0;
        for _ in 0..30 {
            wait(w, 1);
            hits += w.resolved_hits.len();
            let state = w.fighters[1].state.id;
            reacted |= state.is_damage_state() || state == MobStateId::LockSkillDamage;
            reacted |= w.fighters[1].stats.is_stamina_broken();
        }
        assert_eq!(hits, 1, "action {action}");
        (health - w.fighters[1].health, reacted)
    }

    fn left(w: &BattleWorld) -> Option<f32> {
        w.fighters[1].buffs().map(Buffs::frames_left)
    }

    #[test]
    fn pose_k_then_do_or_die_share_the_longer_timer() {
        let mut w = world();
        assert_eq!(attack(&mut w, HIT), (DAMAGE, true));

        let mut w = world();
        use_super(&mut w, 0);
        assert_eq!(attack(&mut w, HIT), (DAMAGE * 1.5, false));
        wait(&mut w, 200);
        use_super(&mut w, 1);
        // The armour stays, the pose's own weakness goes.
        let (damage, reacted) = attack(&mut w, HIT);
        assert!((damage - DAMAGE * 0.9).abs() < 0.01, "{damage}");
        assert!(!reacted);
        // Long after the pose alone would have ended.
        wait(&mut w, 1100);
        assert!(!attack(&mut w, HIT).1);
        let rest = left(&w).unwrap();
        assert_eq!(rest, 1200.0 - 30.0 - 1100.0 - 30.0);
        wait(&mut w, rest as u32 - 1);
        assert_eq!(left(&w), Some(1.0));
        assert!(w.fighters[1].armor().is_some());
        wait(&mut w, 1);
        assert_eq!(left(&w), None);
        assert_eq!(attack(&mut w, HIT), (DAMAGE, true));
    }

    #[test]
    fn the_other_order_shares_the_shorter_timer() {
        let mut w = world();
        use_super(&mut w, 1);
        assert!(attack(&mut w, HIT).1);
        let mut w = world();
        use_super(&mut w, 1);
        use_super(&mut w, 0);
        assert_eq!(left(&w), Some(480.0));
        assert_eq!(attack(&mut w, HIT), (DAMAGE * 1.5, false));
        wait(&mut w, 450);
        assert_eq!(w.fighters[1].buffs(), None);
        assert_eq!(w.fighters[1].stats.defense_scale, HitRates::ONE);
    }

    #[test]
    fn using_a_buff_again_starts_its_time_again() {
        let mut w = world();
        use_super(&mut w, 0);
        wait(&mut w, 400);
        let armor = w.fighters[1].buffs().unwrap().items.effects.clone();
        use_super(&mut w, 0);
        assert_eq!(left(&w), Some(480.0));
        assert_eq!(w.fighters[1].buffs().unwrap().items.effects, armor);
        assert_eq!(w.fighters[1].stats.defense_scale.basic_melee, 1.5);
    }

    #[test]
    fn super_armor_stops_stamina_breaks_but_not_grabs() {
        assert!(attack(&mut world(), STAMINA_BREAK).1);
        let mut w = world();
        use_super(&mut w, 0);
        assert!(!attack(&mut w, STAMINA_BREAK).1);
        assert!(w.fighters[1].reacts_to(damage_type::GRAB, 0));
        assert!(!w.fighters[1].reacts_to(damage_type::NORMAL, 0));
    }

    #[test]
    fn one_armor_takes_the_place_of_another() {
        let mut w = world();
        let f = &mut w.fighters[1];
        f.start_power_up(POSE_K);
        assert_eq!(f.armor(), Some(invuln_type::SUPER_ARMOR));
        f.start_power_up(STAMINA_POSE);
        assert_eq!(f.armor(), Some(invuln_type::STAMINA_ARMOR));
        f.stats.stamina_break_frames = 60.0;
        assert_eq!(f.armor(), None);
        // A transformation has no time, and is not one of these.
        f.start_power_up(TRANSFORMATION);
        assert_eq!(f.buffs().unwrap().id(), STAMINA_POSE);
        f.start_power_up(999);
        assert_eq!(f.buffs().unwrap().id(), STAMINA_POSE);
    }

    #[test]
    fn bigger_gauges_end_with_the_buff() {
        let mut w = world();
        let more = PowerUp {
            id: 27,
            vfx: None,
            items: [None, None],
            bonus: StatBonus {
                ki: 5.5,
                health: 0.5,
                ..StatBonus::ZERO
            },
            frames: 5.0,
        };
        let f = &mut w.fighters[1];
        let mut set = BacSet::clone(f.mob_action.bac());
        set.power_ups = Some(Arc::new(PowerUps { rows: vec![more] }));
        f.set_bac(Arc::new(set));
        let (health, max_ki) = (f.max_health, f.max_ki);
        f.start_power_up(27);
        assert_eq!((f.max_health, f.max_ki), (health * 1.5, 1500.0));
        assert_eq!(f.health, health);
        f.health = f.max_health;
        f.ki = f.max_ki;
        wait(&mut w, 5);
        let f = &w.fighters[1];
        assert_eq!((f.max_health, f.health), (health, health));
        assert_eq!((f.max_ki, f.ki), (max_ki, max_ki));
    }

    #[test]
    fn a_pose_cures_and_keeps_statuses_away() {
        let mut w = world();
        w.fighters[1].poison();
        w.fighters[1].start_power_up(CURE_POSE);
        wait(&mut w, 1);
        assert!(!w.fighters[1].statuses.is_poisoned());
        w.fighters[1].poison();
        assert!(!w.fighters[1].statuses.is_poisoned());
        wait(&mut w, 600);
        w.fighters[1].poison();
        assert!(w.fighters[1].statuses.is_poisoned());
    }

    #[test]
    fn a_buff_can_forbid_skills() {
        let mut w = world();
        w.fighters[1].start_power_up(NO_SKILLS);
        wait(&mut w, 1);
        assert!(w.fighters[1].statuses.forbids_skills());
        wait(&mut w, 600);
        assert!(!w.fighters[1].statuses.forbids_skills());
    }

    #[test]
    fn a_pose_guards_by_itself_unless_armor_is_in_the_way() {
        let mut w = world();
        w.fighters[1].start_power_up(GUARD_POSE);
        wait(&mut w, 1);
        assert!(w.fighters[1].guards_by_itself());
        assert!(!w.fighters[1].just_guards_by_itself(true));
        w.fighters[1].start_power_up(POSE_K);
        assert!(!w.fighters[1].guards_by_itself());
    }

    #[test]
    fn data_input_dodges_blows_while_nothing_else_is_done() {
        let mut w = world();
        w.fighters[1].start_power_up(DODGE);
        wait(&mut w, 1);
        let health = w.fighters[1].health;
        w.fighters[0].enter_skill(HIT, &Default::default());
        let mut dodged = false;
        for _ in 0..30 {
            wait(&mut w, 1);
            dodged |= w.fighters[1].state.id == MobStateId::SwaySkill;
        }
        assert!(dodged);
        assert_eq!(w.fighters[1].health, health);

        // Poison and doing something else get in the way.
        let f = &mut w.fighters[1];
        f.change_state(MobStateId::Fw);
        assert!(f.dodges_blows());
        f.poison();
        assert!(!f.dodges_blows());
        f.statuses = Default::default();
        f.change_state(MobStateId::Run);
        assert!(!f.dodges_blows());
    }

    /// The second fighter's actions have a dodge on.
    fn dodging(func_type: u16, params: [f32; 5]) -> BattleWorld {
        let mut w = world();
        let mut set = BacSet::clone(w.fighters[1].mob_action.bac());
        for file in set.slots.iter_mut().flatten() {
            for entry in &mut file.entries {
                entry
                    .types
                    .retain(|t| !matches!(t, BacTypeItems::Function(_)));
                entry.types.push(BacTypeItems::Function(vec![BacFunction {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 1000,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    func_type,
                    unk0a: 0,
                    params,
                }]));
            }
        }
        w.fighters[1].set_bac(Arc::new(set));
        wait(&mut w, 2);
        w
    }

    /// The first fighter attacks. The states of the second one afterwards.
    fn attacked(w: &mut BattleWorld, attack: i32) -> Vec<MobStateId> {
        w.fighters[0].enter_skill(attack, &Default::default());
        // The dodging clips of the game make invincible, those of the tests do not.
        w.fighters[0].mob_action.spend_hitboxes();
        let mut states = Vec::new();
        for _ in 0..90 {
            wait(w, 1);
            states.push(w.fighters[1].state.id);
        }
        states
    }

    #[test]
    fn ultra_instinct_dodges_basic_attacks_for_stamina() {
        let mut w = dodging(functions::DODGE_IN_FORM, [100.0, 100.0, 30.0, 0.0, 0.0]);
        let health = w.fighters[1].health;
        // Not in another form.
        assert!(w.fighters[1].ready_dodge().is_none());
        w.fighters[1].start_form(30, 0, None, 0);
        wait(&mut w, 1);
        let dodge = w.fighters[1].ready_dodge().unwrap();
        assert_eq!(
            (dodge.state, dodge.stamina),
            (MobStateId::SwayAvater, 100.0)
        );
        // Statuses get in the way.
        let f = &mut w.fighters[1];
        f.poison();
        assert!(f.ready_dodge().is_none());
        f.statuses = Default::default();
        assert!(f.ready_dodge().is_some());

        let stamina = w.fighters[1].stamina;
        w.fighters[0].enter_skill(HIT, &Default::default());
        while w.fighters[1].state.id != MobStateId::SwayAvater {
            wait(&mut w, 1);
            assert_eq!(w.fighters[1].health, health);
        }
        assert_eq!(w.fighters[1].stamina, stamina - 100.0);
    }

    #[test]
    fn a_dodge_with_the_last_stamina_breaks_the_guard() {
        let mut w = dodging(functions::DODGE, [100.0, 0.0, 0.0, 0.0, 0.0]);
        w.fighters[1].stamina = 40.0;
        let health = w.fighters[1].health;
        let states = attacked(&mut w, HIT);
        let first = states.iter().position(|s| *s == MobStateId::SwayGks);
        let broken = states.iter().position(|s| *s == MobStateId::GuardBreak);
        assert!(first.unwrap() < broken.unwrap());
        assert_eq!(w.fighters[1].health, health);
        assert!(w.fighters[1].ready_dodge().is_none());
    }

    #[test]
    fn a_dodge_can_need_low_health() {
        let mut w = dodging(functions::DODGE_LOW_HEALTH, [75.0, 50.0, 0.0, 0.0, 0.0]);
        assert!(w.fighters[1].ready_dodge().is_none());
        w.fighters[1].health = w.fighters[1].max_health * 0.5;
        let dodge = w.fighters[1].ready_dodge().unwrap();
        assert_eq!((dodge.state, dodge.stamina), (MobStateId::SwayFok, 75.0));
    }

    #[test]
    fn skills_and_strong_shots_are_not_dodged() {
        let mut w = dodging(functions::DODGE, [100.0, 0.0, 0.0, 0.0, 0.0]);
        w.fighters[0].enter_skill(HIT, &Default::default());
        w.fighters[0].mob_action.spend_hitboxes();
        while w.hits.is_empty() {
            wait(&mut w, 1);
        }
        let blow = w.hits[0].clone();
        w.fighters[1].change_state(MobStateId::Fw);
        wait(&mut w, 1);
        let dodges = |skill_slot, power: Option<i16>| {
            let mut w = w.clone();
            let shot = power.map(|power| ShotHit {
                id: 1,
                bank: Arc::new(ShotBank {
                    category: 0,
                    number: 0,
                    skill_id: 0,
                    bsa: Default::default(),
                    bdm: w.fighters[0].mob_action.bac().chara_bdm.clone(),
                }),
                attack: 100.0,
                power,
            });
            let bank = if shot.is_some() {
                BdmBank::Shot
            } else {
                blow.bank
            };
            w.hits = vec![HitResult {
                skill_slot,
                shot,
                bank,
                ..blow.clone()
            }];
            w.resolve_hits();
            w.fighters[1].state.id == MobStateId::SwayGks
        };
        assert!(dodges(-1, None));
        assert!(!dodges(0, None));
        assert!(dodges(7, Some(0x5f)));
        assert!(!dodges(7, Some(0x60)));
        assert!(!dodges(4, Some(1)));
    }

    #[test]
    fn a_kept_target_cannot_be_let_go_and_its_loss_ends_the_buff() {
        let mut w = world();
        w.fighters[1].lock_on = Some(0);
        w.fighters[1].start_power_up(KEEP_TARGET);
        let press = PlayerInput {
            buttons: crate::input::buttons::LOCK_ON,
            ..PlayerInput::default()
        };
        for i in 0..20 {
            let input = if i % 4 < 2 {
                press
            } else {
                PlayerInput::default()
            };
            w.step(&[PlayerInput::default(), input]);
            assert_eq!(w.fighters[1].lock_on, Some(0));
        }
        assert!(w.fighters[1].statuses.is_provoked());
        w.fighters[1].lock_on = None;
        wait(&mut w, 2);
        assert_eq!(w.fighters[1].buffs(), None);
        assert!(!w.fighters[1].statuses.is_provoked());
    }

    #[test]
    fn stronger_ultimates_last_until_another_power_up_ends_them() {
        let mut w = world();
        let rate = |w: &BattleWorld, slot| {
            let hit = crate::super_soul::SoulHit {
                slot,
                is_charged: false,
                is_guarded: false,
            };
            w.soul_damage_rate(1, 0, hit)
        };
        w.fighters[1].start_power_up(ULTIMATES);
        assert_eq!([rate(&w, 0), rate(&w, 4), rate(&w, -1)], [1.0, 1.1, 1.0]);
        w.fighters[1].start_power_up(END);
        wait(&mut w, 1);
        assert_eq!(w.fighters[1].buffs(), None);
        assert_eq!(rate(&w, 4), 1.0);
    }

    #[test]
    fn some_items_only_work_during_certain_ultimates() {
        let gain = ItemEffect {
            kind: effect_kind::STAMINA,
            condition: condition::DURING_ULTIMATE,
            times: -1,
            amount: 0.2,
            values: [50.0, 2020.0, -1.0, -1.0, -1.0, -1.0],
            amounts: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            bonus: StatBonus::ZERO,
        };
        let drain = ItemEffect {
            condition: ALWAYS,
            amount: -0.2,
            ..gain.clone()
        };
        let mut row = power_ups().rows[1].clone();
        row.items[0] = Some(PowerUpItem {
            id: 496,
            effects: [Some(drain), Some(gain), None],
        });
        let mut items = ItemEffects::new();
        items.add(&row);
        let during = |number| Moment {
            ultimate: Some(number),
            ..Moment::default()
        };
        assert_eq!(items.tick(&Moment::default())[2], -0.2);
        assert_eq!(items.tick(&during(51))[2], -0.2);
        assert_eq!(items.tick(&during(2020))[2], 0.0);
    }

    #[test]
    fn buffs_are_rolled_back_and_hashed() {
        let mut w = world();
        let before = w.clone();
        let plain = Simulation::checksum(&w);
        w.fighters[1].start_power_up(POSE_K);
        let buffed = Simulation::checksum(&w);
        assert_ne!(plain, buffed);
        w.fighters[1].buffs.as_mut().unwrap().frames_left -= 1.0;
        assert_ne!(buffed, Simulation::checksum(&w));
        assert_eq!(Simulation::checksum(&before), plain);
    }
}
