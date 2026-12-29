//! Super Souls (`toki_formats::super_soul`): up to three effects that a
//! fighter brings into the battle. Each works all the time, as long as
//! something is so, or for a while once something happens. The decomp does not
//! have this, so the rules come from `DBXV2.exe` (0x14004e100, 0x140056200 and
//! what they call).
//!
//! `docs/PLACEHOLDERS.md` 1.12 lists what is left out. [`supports`] tells which
//! effects do all that they should.

use std::sync::Arc;

use toki_formats::chara_stats::CharaStats;
use toki_formats::power_up::{StatBonus, effect_kind};
use toki_formats::super_soul::{EffectId, SoulEffect, SuperSoul, condition, target};

use crate::BattleWorld;
use crate::buffs::{armor_of, hash_stats};
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;

/// Conditions on health have to be true for this many ticks before stats
/// change (0x14005c3d0).
const SETTLE_TICKS: u8 = 5;
/// How long a name is on screen, with some to spare.
const NAME_TICKS: u32 = 330;

#[derive(Debug, Clone, Copy, PartialEq)]
struct EffectState {
    /// How often it can still start, or -1 for no end.
    times: i32,
    /// How many of it work: 0 or 1, or more if it stacks.
    count: u32,
    /// Of an effect with a time.
    frames_left: f32,
    /// Ticks that the condition has been true.
    settled: u8,
}

/// A fighter's Super Soul in a battle.
#[derive(Debug, Clone, PartialEq)]
pub struct SoulState {
    soul: Arc<SuperSoul>,
    /// The fighter's stats without any changes.
    pub(crate) base: CharaStats,
    effects: Vec<EffectState>,
    /// Ticks of the fight so far.
    ticks: u32,
    /// Ticks since the name last appeared.
    named: Option<u32>,
    /// How many effects have started, and what the last one looked like.
    starts: u32,
    start_vfx: Option<EffectId>,
    /// The skill slot that played, and whether the guard was broken, a tick
    /// ago.
    last_slot: i32,
    was_broken: bool,
}

/// What the HUD shows by the stamina bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoulIcon {
    /// Picture of `STATES_3`.
    pub picture: u32,
    /// Until it ends, if it has a time.
    pub frames_left: Option<f32>,
}

/// Whether the sim does everything that the effect should. Of the others,
/// the stats and the looks still work if the condition does.
pub fn supports(effect: &SoulEffect) -> bool {
    use condition::*;
    use effect_kind as kind;
    let has_condition = matches!(
        effect.condition,
        ALWAYS | ALLY_KO | ENEMY_KO..=EVASIVE | REINFORCEMENT | AWOKEN | BATTLE_TIME..=STAMINA_BELOW
            | JUST_GUARD | GUARD_BROKEN | DURING_SUPER..=DURING_EVASIVE
            | MORE_KI_THAN_TARGET | LESS_KI_THAN_TARGET
    );
    let has_kind = matches!(
        effect.kind,
        0..=6 | kind::SUPER_ARMOR..=kind::STAMINA_ARMOR
            | kind::FREE_KI | kind::STAMINA_COST
            | kind::KI_ONCE..=kind::STAMINA_SHARE_ONCE
    );
    has_condition && has_kind && is_own(effect)
}

/// Allies would get the effects of the whole team as well, but there are none
/// in the engine's battles.
fn is_own(effect: &SoulEffect) -> bool {
    matches!(effect.target, target::OWN | target::TEAM)
}

/// Works as long as something is so. That does not use up the times.
fn is_held(condition: i32) -> bool {
    use condition::*;
    matches!(
        condition,
        HEALTH_ABOVE..=STAMINA_BELOW
            | DURING_SUPER..=DURING_EVASIVE
            | MORE_KI_THAN_TARGET
            | LESS_KI_THAN_TARGET
    )
}

/// Whether the effect is about the skill with this number: one of its values,
/// or any if it has none.
fn is_about(effect: &SoulEffect, number: Option<i32>) -> bool {
    let mut asked = effect.values.iter().filter(|v| **v >= 0.0).peekable();
    asked.peek().is_none() || asked.any(|v| Some(*v as i32) == number)
}

impl SoulState {
    pub fn soul(&self) -> &SuperSoul {
        &self.soul
    }

    fn active(&self) -> impl Iterator<Item = (&SoulEffect, &EffectState)> {
        let all = self.soul.effects.iter().zip(&self.effects);
        all.filter(|(_, state)| state.count > 0)
    }

    pub(crate) fn bonus(&self) -> StatBonus {
        self.active()
            .flat_map(|(effect, state)| (0..state.count).map(|_| effect.bonus))
            .fold(StatBonus::ZERO, |sum, bonus| sum.plus(bonus))
    }

    pub(crate) fn armor(&self) -> Option<i16> {
        self.active().find_map(|(effect, _)| armor_of(effect.kind))
    }

    /// The factor on the stamina that commands cost.
    pub(crate) fn stamina_cost(&self) -> f32 {
        self.active()
            .filter(|(effect, _)| effect.kind == effect_kind::STAMINA_COST)
            .fold(1.0, |all, (effect, _)| all * effect.amount)
    }

    fn has_free_ki(&self) -> bool {
        self.active().any(|(e, _)| e.kind == effect_kind::FREE_KI)
    }

    /// The name to show and for how many ticks it has been there. Effects that
    /// always work never show it.
    pub fn shown_name(&self) -> Option<(&str, u32)> {
        Some((&self.soul.name, self.named?))
    }

    /// How many effects have started so far, and what the last one shows once.
    pub fn starts(&self) -> (u32, Option<EffectId>) {
        (self.starts, self.start_vfx)
    }

    /// What shows on the fighter as long as an effect works.
    pub fn lasting_vfx(&self) -> Option<EffectId> {
        self.active().find_map(|(effect, _)| effect.lasting_vfx)
    }

    /// 0x14005e190: the first effect that has a condition, or shows something.
    pub fn icon(&self) -> Option<SoulIcon> {
        let mut shown = self.active().filter(|(effect, _)| {
            effect.condition != condition::ALWAYS || effect.lasting_vfx.is_some()
        });
        shown.next().map(|(effect, state)| SoulIcon {
            picture: effect.icon,
            frames_left: effect.frames.map(|_| state.frames_left),
        })
    }

    /// Starts an effect if it still can. Returns what that gives at once.
    fn start(&mut self, index: usize) -> Option<&SoulEffect> {
        let effect = &self.soul.effects[index];
        let state = &mut self.effects[index];
        let is_active = state.count > 0;
        if state.times == 0
            || !is_own(effect)
            || (is_active && effect.frames.is_none() && !effect.stacks)
        {
            return None;
        }
        if state.times > 0 && !is_held(effect.condition) {
            state.times -= 1;
        }
        state.count = if effect.stacks { state.count + 1 } else { 1 };
        state.frames_left = effect.frames.unwrap_or(0.0);
        self.show(index);
        Some(&self.soul.effects[index])
    }

    /// 0x140063760, 0x1401b7690.
    fn show(&mut self, index: usize) {
        self.starts += 1;
        // Of those that start together, the first is seen.
        if self.named != Some(0) || self.start_vfx.is_none() {
            self.start_vfx = self.soul.effects[index].start_vfx;
        }
        self.named = Some(0);
    }

    /// What the effects give in this tick, for the most there can be. Those
    /// whose time is over end; returns whether any did.
    fn tick_effects(&mut self, [health, ki, stamina]: [f32; 3]) -> ([f32; 3], bool) {
        let mut gains = [0.0; 3];
        let mut has_ended = false;
        for (effect, state) in self.soul.effects.iter().zip(&mut self.effects) {
            if state.count == 0 {
                continue;
            }
            let amount = effect.amount * state.count as f32;
            match effect.kind {
                effect_kind::HEALTH => gains[0] += amount,
                effect_kind::HEALTH_SHARE => gains[0] += amount * health,
                effect_kind::KI => gains[1] += amount,
                effect_kind::KI_SHARE => gains[1] += amount * ki,
                effect_kind::STAMINA => gains[2] += amount,
                effect_kind::STAMINA_SHARE => gains[2] += amount * stamina,
                _ => {}
            }
            if effect.frames.is_some() {
                state.frames_left -= 1.0;
                if state.frames_left <= 0.0 {
                    state.count = 0;
                    has_ended = true;
                }
            }
        }
        (gains, has_ended)
    }
}

impl Fighter {
    pub fn super_soul(&self) -> Option<&SoulState> {
        self.super_soul.as_deref()
    }

    /// Gives the fighter a Super Soul before a battle, after its stats.
    pub fn set_super_soul(&mut self, soul: Arc<SuperSoul>) {
        let effects = soul.effects.iter().map(|effect| EffectState {
            times: effect.times,
            count: u32::from(effect.condition == condition::ALWAYS && is_own(effect)),
            frames_left: effect.frames.unwrap_or(0.0),
            settled: 0,
        });
        let base = self.base_stats();
        self.super_soul = Some(Box::new(SoulState {
            effects: effects.collect(),
            soul,
            base,
            ticks: 0,
            named: None,
            starts: 0,
            start_vfx: None,
            last_slot: -1,
            was_broken: false,
        }));
        let is_full = (
            self.health >= self.max_health,
            self.stamina >= self.max_stamina,
        );
        self.apply_bonuses(&base);
        if is_full.0 {
            self.health = self.max_health;
        }
        if is_full.1 {
            self.stamina = self.max_stamina;
        }
    }

    /// Skills cost no ki.
    pub(crate) fn keeps_ki(&self) -> bool {
        self.perks.free_ki || self.super_soul().is_some_and(SoulState::has_free_ki)
    }

    /// Something happened to the fighter that can set its Super Soul off
    /// (0x14004e100). `value` is the number of the skill, if it is about one.
    pub(crate) fn soul_event(&mut self, condition: i32, value: Option<i32>) {
        let Some(soul) = &self.super_soul else { return };
        let waiting: Vec<usize> = (soul.soul.effects.iter().enumerate())
            .filter(|(_, effect)| effect.condition == condition)
            // The values of the others are not about skills.
            .filter(|(_, effect)| value.is_none() || is_about(effect, value))
            .map(|(i, _)| i)
            .collect();
        self.start_effects(&waiting);
    }

    fn start_effects(&mut self, which: &[usize]) {
        let mut has_started = false;
        for &index in which {
            let Some(effect) = self.super_soul.as_mut().and_then(|s| s.start(index)) else {
                continue;
            };
            has_started = true;
            let (kind, amount) = (effect.kind, effect.amount);
            if self.stats.ko {
                continue;
            }
            match kind {
                effect_kind::KI_ONCE => self.gain([0.0, amount, 0.0]),
                effect_kind::KI_SHARE_ONCE => self.gain([0.0, amount * self.max_ki, 0.0]),
                effect_kind::STAMINA_ONCE => self.gain([0.0, 0.0, amount]),
                effect_kind::STAMINA_SHARE_ONCE => {
                    self.gain([0.0, 0.0, amount * self.max_stamina]);
                }
                _ => {}
            }
        }
        if has_started {
            self.update_soul_stats();
        }
    }

    fn update_soul_stats(&mut self) {
        let base = self.base_stats();
        self.apply_bonuses(&base);
    }

    /// The transformation ends, and with it what works as long as it does.
    pub(crate) fn end_awoken_souls(&mut self) {
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        for (effect, state) in soul.soul.effects.iter().zip(&mut soul.effects) {
            if effect.condition == condition::AWOKEN && effect.frames.is_none() {
                state.count = 0;
            }
        }
    }

    /// One tick of the Super Soul (0x140056200). `is_fighting` is false before
    /// and after the fight; `target_ki` is that of the locked target.
    pub(crate) fn tick_super_soul(&mut self, is_fighting: bool, target_ki: Option<f32>) {
        let slot = self.mob_action.active_skill_slot();
        let is_broken = self.stats.is_stamina_broken();
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        soul.named = soul.named.map(|t| t + 1).filter(|t| *t < NAME_TICKS);
        soul.ticks += u32::from(is_fighting);
        let new_slot = std::mem::replace(&mut soul.last_slot, slot) != slot;
        let is_newly_broken = !std::mem::replace(&mut soul.was_broken, is_broken) && is_broken;

        if let Some((during, number)) = self.skill_in_use().filter(|_| new_slot) {
            self.soul_event(used(during), number);
        }
        if is_newly_broken {
            self.soul_event(condition::GUARD_BROKEN, None);
        }
        let (starting, has_ended) = self.watch_conditions(is_fighting, target_ki);
        self.start_effects(&starting);

        let most = [self.max_health, self.max_ki, self.max_stamina];
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        let (gains, is_over) = soul.tick_effects(most);
        if !self.stats.ko {
            self.gain(gains);
        }
        if has_ended || is_over {
            self.update_soul_stats();
        }
    }

    /// The condition of using the skill that plays, and the skill's number.
    fn skill_in_use(&self) -> Option<(i32, Option<i32>)> {
        let slot = self.mob_action.active_skill_slot();
        let during = match slot {
            0..=3 => condition::DURING_SUPER,
            4 | 5 => condition::DURING_ULTIMATE,
            6 => condition::DURING_EVASIVE,
            _ => return None,
        };
        let info = self.mob_action.bac().skill_info[slot as usize].as_ref();
        Some((during, info.map(|i| i.number)))
    }

    /// Which effects start because of how the fighter is now. Those that this
    /// ends, end here; also returns whether there were any.
    fn watch_conditions(
        &mut self,
        is_fighting: bool,
        target_ki: Option<f32>,
    ) -> (Vec<usize>, bool) {
        use condition::*;
        let alive = !self.stats.ko;
        let unbroken = alive && !self.stats.is_stamina_broken();
        let health = self.health / self.max_health * 100.0;
        let ki = self.ki / self.max_ki * 100.0;
        let stamina = self.stamina / self.max_stamina * 100.0;
        let own_ki = self.ki;
        let skill = self.skill_in_use();
        let mut starting = Vec::new();
        let mut has_ended = false;
        let Some(soul) = &mut self.super_soul else {
            return (starting, has_ended);
        };
        let ticks = soul.ticks;
        for (i, (effect, state)) in (soul.soul.effects.iter().zip(&mut soul.effects)).enumerate() {
            let value = effect.values[0];
            let holds = match effect.condition {
                BATTLE_TIME => {
                    // The tick in which the time comes.
                    let at = (value.max(0.0) * 60.0) as u32;
                    if is_fighting && ticks == at + 1 {
                        starting.push(i);
                    }
                    continue;
                }
                HEALTH_FELL => {
                    if alive && health <= value && state.count == 0 && is_fighting {
                        starting.push(i);
                    }
                    continue;
                }
                HEALTH_ABOVE => health >= value,
                KI_ABOVE => ki >= value,
                STAMINA_ABOVE => unbroken && stamina >= value,
                HEALTH_BELOW => alive && health <= value,
                KI_BELOW => ki <= value,
                STAMINA_BELOW => stamina <= value,
                MORE_KI_THAN_TARGET => target_ki.is_some_and(|ki| own_ki > ki),
                LESS_KI_THAN_TARGET => target_ki.is_some_and(|ki| own_ki < ki),
                DURING_SUPER..=DURING_EVASIVE => skill.is_some_and(|(during, number)| {
                    during == effect.condition && is_about(effect, number)
                }),
                _ => continue,
            };
            if !holds {
                state.settled = 0;
                has_ended |= state.count > 0;
                state.count = 0;
                continue;
            }
            state.settled = state.settled.saturating_add(1);
            let on_health = matches!(effect.condition, HEALTH_ABOVE | HEALTH_BELOW);
            let heals = matches!(effect.kind, effect_kind::HEALTH | effect_kind::HEALTH_SHARE);
            let is_settled = !on_health || heals || state.settled >= SETTLE_TICKS;
            if state.count == 0 && is_settled && state.times != 0 && is_own(effect) {
                starting.push(i);
            }
        }
        (starting, has_ended)
    }
}

/// The condition of having started what `during` is about.
fn used(during: i32) -> i32 {
    match during {
        condition::DURING_SUPER => condition::SUPER,
        condition::DURING_ULTIMATE => condition::ULTIMATE,
        _ => condition::EVASIVE,
    }
}

impl BattleWorld {
    /// Tells the Super Souls what this tick's hits did. `was_ko` is who was out
    /// before them.
    pub(crate) fn tell_super_souls(&mut self, was_ko: &[bool]) {
        for i in 0..self.resolved_hits.len() {
            let hit = &self.resolved_hits[i];
            if hit.just_guarded {
                let victim = hit.victim;
                self.fighters[victim].soul_event(condition::JUST_GUARD, None);
            }
        }
        for (out, &was_ko) in was_ko.iter().enumerate() {
            let fighter = &self.fighters[out];
            if was_ko || !fighter.stats.ko {
                continue;
            }
            let (team, winner) = (fighter.team, fighter.stats.last_attacker);
            for (i, other) in self.fighters.iter_mut().enumerate() {
                if i == out {
                    continue;
                } else if other.team == team {
                    other.soul_event(condition::ALLY_KO, None);
                } else if winner == Some(i) {
                    other.soul_event(condition::ENEMY_KO, None);
                }
            }
        }
    }
}

impl Checksum for SoulState {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            soul,
            base,
            effects,
            ticks,
            named,
            starts,
            start_vfx,
            last_slot,
            was_broken,
        } = self;
        soul.id.checksum(h);
        hash_stats(base, h);
        for state in effects {
            let EffectState {
                times,
                count,
                frames_left,
                settled,
            } = state;
            times.checksum(h);
            count.checksum(h);
            frames_left.checksum(h);
            u32::from(*settled).checksum(h);
        }
        ticks.checksum(h);
        named.checksum(h);
        starts.checksum(h);
        let vfx = start_vfx.map(|(package, id)| u64::from(package) << 32 | u64::from(id));
        vfx.is_some().checksum(h);
        vfx.unwrap_or(0).checksum(h);
        last_slot.checksum(h);
        was_broken.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::chara_stats::HitRates;

    use super::*;
    use crate::damage::invuln_type;
    use crate::damage::tests::{build_bdm, combat_world};
    use crate::mob_action::{BacSet, SkillInfo, slot};
    use crate::scenario::demo_bac;
    use crate::{PlayerInput, Simulation};

    const BEAM: i32 = 104;

    fn melee(share: f32) -> StatBonus {
        StatBonus {
            attack: HitRates {
                basic_melee: share,
                ..HitRates::ZERO
            },
            ..StatBonus::ZERO
        }
    }

    /// Makes normal attacks a tenth stronger, without an end.
    fn effect(condition: i32, value: f32) -> SoulEffect {
        SoulEffect {
            kind: 0,
            condition,
            times: -1,
            stacks: false,
            frames: None,
            values: [value, -1.0, -1.0, -1.0, -1.0, -1.0],
            amount: 0.0,
            target: target::OWN,
            start_vfx: Some((0, 70)),
            lasting_vfx: Some((0, 71)),
            icon: 6,
            bonus: melee(0.1),
        }
    }

    /// Gives for `seconds`, and changes no stats.
    fn gain(condition: i32, value: f32, kind: i32, amount: f32, seconds: f32) -> SoulEffect {
        SoulEffect {
            kind,
            times: 1,
            frames: Some(seconds * 60.0),
            amount,
            bonus: StatBonus::ZERO,
            ..effect(condition, value)
        }
    }

    /// The first fighter has a soul with these effects, and [`BEAM`] as its
    /// first super.
    fn world(effects: Vec<SoulEffect>) -> BattleWorld {
        assert!(effects.iter().all(supports));
        let mut w = combat_world(build_bdm(64, |_, _, _| {}), |_| {});
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        set.slots[slot::SKILL0] = Some(demo_bac());
        set.skill_info[0] = Some(SkillInfo {
            number: BEAM,
            ..Default::default()
        });
        w.fighters[0].set_bac(Arc::new(set));
        w.fighters[0].set_super_soul(Arc::new(SuperSoul {
            id: 102,
            name: "Go!".to_owned(),
            effects,
        }));
        w
    }

    fn wait(w: &mut BattleWorld, ticks: u32) {
        for _ in 0..ticks {
            w.step(&[PlayerInput::default(); 2]);
        }
    }

    /// How many tenths stronger normal attacks are.
    fn tenths(w: &BattleWorld) -> i32 {
        let power = w.fighters[0].stats.attack_scale.basic_melee;
        ((power - 1.0) * 10.0).round() as i32
    }

    fn soul(w: &BattleWorld) -> &SoulState {
        w.fighters[0].super_soul().unwrap()
    }

    #[test]
    fn what_always_works_starts_silently() {
        let mut hidden = effect(condition::ALWAYS, -1.0);
        hidden.lasting_vfx = None;
        hidden.bonus.health = 0.5;
        let mut w = world(vec![hidden.clone()]);
        assert_eq!(tenths(&w), 1);
        let f = &w.fighters[0];
        assert_eq!(f.health, f.max_health);
        assert_eq!(f.max_health, w.fighters[1].max_health * 1.5);
        wait(&mut w, 10);
        assert_eq!(soul(&w).shown_name(), None);
        assert_eq!(soul(&w).starts().0, 0);
        assert_eq!(soul(&w).icon(), None);

        // One that shows something has its icon.
        hidden.lasting_vfx = Some((0, 71));
        let w = world(vec![hidden]);
        assert_eq!(soul(&w).shown_name(), None);
        assert_eq!(soul(&w).lasting_vfx(), Some((0, 71)));
        let icon = SoulIcon {
            picture: 6,
            frames_left: None,
        };
        assert_eq!(soul(&w).icon(), Some(icon));
    }

    #[test]
    fn low_health_works_until_it_is_over() {
        let mut w = world(vec![effect(condition::HEALTH_BELOW, 25.0)]);
        let full = w.fighters[0].max_health;
        w.fighters[0].health = full * 0.26;
        wait(&mut w, 20);
        assert_eq!((tenths(&w), soul(&w).starts().0), (0, 0));

        w.fighters[0].health = full * 0.25;
        wait(&mut w, u32::from(SETTLE_TICKS) - 1);
        assert_eq!(tenths(&w), 0);
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 1);
        assert_eq!(soul(&w).starts(), (1, Some((0, 70))));
        assert_eq!(soul(&w).shown_name(), Some(("Go!", 0)));
        assert!(soul(&w).icon().is_some());
        wait(&mut w, NAME_TICKS - 1);
        assert_eq!(soul(&w).shown_name(), Some(("Go!", NAME_TICKS - 1)));
        wait(&mut w, 1);
        assert_eq!((soul(&w).shown_name(), tenths(&w)), (None, 1));

        w.fighters[0].health = full;
        wait(&mut w, 1);
        assert_eq!((tenths(&w), soul(&w).icon()), (0, None));
        // And again.
        w.fighters[0].health = 1.0;
        wait(&mut w, 10);
        assert_eq!((tenths(&w), soul(&w).starts().0), (1, 2));
    }

    #[test]
    fn a_gain_comes_once_and_in_frames() {
        let share = gain(
            condition::HEALTH_FELL,
            50.0,
            effect_kind::KI_SHARE,
            0.1,
            0.1,
        );
        let mut w = world(vec![share]);
        w.fighters[0].ki = 0.0;
        w.fighters[0].health = w.fighters[0].max_health * 0.4;
        wait(&mut w, 1);
        let max = w.fighters[0].max_ki;
        assert!((w.fighters[0].ki - max * 0.1).abs() < 1e-3);
        wait(&mut w, 20);
        assert!((w.fighters[0].ki - max * 0.6).abs() < 1e-3);
        // Used up.
        w.fighters[0].health = w.fighters[0].max_health;
        wait(&mut w, 10);
        w.fighters[0].health = 1.0;
        wait(&mut w, 10);
        assert_eq!(soul(&w).starts().0, 1);
    }

    #[test]
    fn some_wait_for_the_battle_s_time() {
        let mut w = world(vec![
            effect(condition::BATTLE_TIME, 0.0),
            effect(condition::BATTLE_TIME, 0.5),
        ]);
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 1);
        wait(&mut w, 29);
        assert_eq!(tenths(&w), 1);
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 2);
    }

    #[test]
    fn skills_set_off_what_asks_for_them() {
        let mut while_used = effect(condition::DURING_SUPER, -1.0);
        while_used.bonus = melee(0.2);
        let mut timed = effect(condition::SUPER, BEAM as f32);
        timed.frames = Some(40.0);
        let other = effect(condition::SUPER, 7.0);
        let ultimate = effect(condition::ULTIMATE, -1.0);
        let mut w = world(vec![while_used, timed, other, ultimate]);
        let first = w.fighters[0].mob_action.bac().base_ids[slot::SKILL0];
        w.fighters[0].enter_skill(first, &Default::default());
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 3);
        let left = |w: &BattleWorld| soul(w).active().last().map(|(_, s)| s.frames_left);
        assert_eq!(left(&w), Some(39.0));
        // It does not start over while the skill goes on.
        wait(&mut w, 2);
        assert_eq!(left(&w), Some(37.0));
        w.fighters[0].change_state(crate::MobStateId::Fw);
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 1);
        wait(&mut w, 40);
        assert_eq!(tenths(&w), 0);
    }

    #[test]
    fn events_stack_or_start_over() {
        let mut stacks = effect(condition::JUST_GUARD, -1.0);
        (stacks.stacks, stacks.times) = (true, 3);
        let mut w = world(vec![stacks]);
        for expected in [1, 2, 3, 3] {
            w.fighters[0].soul_event(condition::JUST_GUARD, None);
            assert_eq!(tenths(&w), expected);
        }

        let mut timed = effect(condition::JUST_GUARD, -1.0);
        timed.frames = Some(20.0);
        let mut w = world(vec![timed]);
        w.fighters[0].soul_event(condition::JUST_GUARD, None);
        wait(&mut w, 15);
        w.fighters[0].soul_event(condition::JUST_GUARD, None);
        wait(&mut w, 15);
        assert_eq!((tenths(&w), soul(&w).starts().0), (1, 2));
        wait(&mut w, 5);
        assert_eq!(tenths(&w), 0);
    }

    #[test]
    fn a_broken_guard_and_a_ko_are_events() {
        let mut w = world(vec![
            effect(condition::GUARD_BROKEN, -1.0),
            effect(condition::ENEMY_KO, 1.0),
        ]);
        let f = &mut w.fighters[0];
        f.stats
            .start_stamina_break(1.0, &mut f.stamina, f.max_stamina);
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 1);
        w.fighters[1].stats.last_attacker = Some(0);
        w.fighters[1].stats.ko = true;
        w.tell_super_souls(&[false, false]);
        assert_eq!(tenths(&w), 2);
    }

    #[test]
    fn armor_and_costs_come_from_souls_too() {
        let mut armor = effect(condition::ALWAYS, -1.0);
        armor.kind = effect_kind::SUPER_ARMOR;
        let mut cost = effect(condition::ALWAYS, -1.0);
        (cost.kind, cost.amount) = (effect_kind::STAMINA_COST, 0.5);
        let mut free = effect(condition::ALWAYS, -1.0);
        free.kind = effect_kind::FREE_KI;
        let w = world(vec![armor, cost, free]);
        let f = &w.fighters[0];
        assert_eq!(f.armor(), Some(invuln_type::SUPER_ARMOR));
        assert_eq!(f.stamina_cost_rate(), 0.5);
        assert!(f.keeps_ki() && !w.fighters[1].keeps_ki());
    }

    #[test]
    fn souls_are_part_of_the_checksum() {
        let mut w = world(vec![effect(condition::HEALTH_BELOW, 25.0)]);
        w.fighters[0].health = 1.0;
        let before = w.clone();
        wait(&mut w, 8);
        let mut again = before.clone();
        wait(&mut again, 8);
        assert_eq!(Simulation::checksum(&w), Simulation::checksum(&again));
        again.fighters[0].super_soul.as_mut().unwrap().effects[0].count = 0;
        assert_ne!(Simulation::checksum(&w), Simulation::checksum(&again));
    }
}
