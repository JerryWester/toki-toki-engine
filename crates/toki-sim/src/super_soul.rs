//! Super Souls (`toki_formats::super_soul`): up to three effects that a
//! fighter brings into the battle. Each works all the time, as long as
//! something is so, or for a while once something happens. The decomp does not
//! have this, so the rules come from `DBXV2.exe` (0x14004e100, 0x140056200 and
//! what they call).
//!
//! The trait of a created character's race is an item of the same kind that
//! works beside the Super Soul, so its effects are kept with those.
//!
//! `docs/PLACEHOLDERS.md` 1.13 lists what is left out. [`supports`] tells which
//! effects do all that they should.

use std::sync::Arc;

use toki_formats::chara_stats::CharaStats;
use toki_formats::power_up::{StatBonus, effect_kind};
use toki_formats::skill::AWOKEN_SLOT;
use toki_formats::super_soul::{
    EffectId, RAPID_KI_BLAST, SoulEffect, SuperSoul, condition, skills, target,
};

use crate::buffs::{armor_of, hash_stats};
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::hit::SpecialHit;
use crate::imposed::{self, is_on_others};
use crate::mob_action::slot;
use crate::mob_state::MobStateId;
use crate::status::free;
use crate::taunt::Taunt;
use crate::{BattleWorld, EmRandom};

/// Conditions on health have to be true for this many ticks before stats
/// change (0x14005c3d0).
const SETTLE_TICKS: u8 = 5;
/// The first actions of throws (`MobGrab`), from 600 on (0x14005899d).
const THROWS: [i32; 8] = [600, 601, 605, 610, 620, 621, 630, 631];
/// Actions of a boost dash that count as one (0x14005c9f0).
const DASHES: [i32; 3] = [8, 11, 455];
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
    /// Frames until the next event counts, for those that wait.
    pause: i32,
    /// Hits that it still holds, if that is what it does.
    hits: i32,
}

impl EffectState {
    /// Whether an event counts, for the conditions where some do not
    /// (0x14004ce00). If so, the next ones have to wait for `pause` frames.
    fn take_turn(&mut self, pause: i32) -> bool {
        let is_over = self.pause <= 0;
        if is_over {
            self.pause = pause;
        }
        is_over
    }
}

/// A fighter's Super Soul in a battle.
#[derive(Debug, Clone, PartialEq)]
pub struct SoulState {
    soul: Arc<SuperSoul>,
    /// The effects from here on are not the Super Soul's, but those of the
    /// fighter's race. They have neither a name nor an icon.
    own_effects: usize,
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
    /// The last skill seen from a target. It counts once, even if the fighter
    /// looks away in the meantime.
    target_skill: Option<(usize, SkillInUse)>,
    /// Who the fighter was locked on to a tick ago.
    last_target: Option<usize>,
    /// The ki has not been below full since [`condition::KI_FULL`] came.
    was_full: bool,
    /// The most ki used at once in this tick, and whether that counted
    /// already for the skill that plays.
    used_ki: f32,
    ki_counted: bool,
    /// Effects on others that started in this tick, or ended.
    imposing: Vec<usize>,
    stopping: Vec<usize>,
    /// How many actions the fighter had started a tick ago.
    last_action: u32,
    /// How many enemies there were when that last changed.
    enemies: usize,
}

/// The condition of using a skill as long as it plays, and its number.
type SkillInUse = (i32, Option<i32>);

/// What a Super Soul looks at in the locked target.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SoulTarget {
    index: usize,
    /// In percent.
    health: f32,
    ki: f32,
    ki_share: f32,
    is_dashing: bool,
    skill: Option<SkillInUse>,
}

/// What the damage bonuses of Super Souls look at in a hit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SoulHit {
    /// Slot of the attacker's skill, or -1.
    pub slot: i32,
    /// It is a charged ki blast.
    pub is_charged: bool,
    pub is_guarded: bool,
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
        ALWAYS | FROM_START | OWN_KO | ALLY_KO | ENEMY_KO..=EVASIVE | REINFORCEMENT..=DID_DAMAGE
            | BATTLE_TIME..=STAMINA_BELOW | SURVIVED | KNOCKED_OUT
            | CHARGED_KI_BLAST | JUST_GUARD | GUARD_BROKEN | DURING_SUPER..=DURING_EVASIVE
            | MORE_KI_THAN_TARGET | LESS_KI_THAN_TARGET
            | CHARGED_KI_BLAST_HIT | HEAVY_SMASH_HIT | CHARGED_ATTACK_HIT
            | SUPER_HIT..=EVASIVE_HIT | HIT_BY_SUPER..=HIT_BY_EVASIVE
            | TARGET_SUPER..=TARGET_EVASIVE | KI_FULL | LOCKED_ON | KI_USED
            | TARGET_HEALTH_BELOW
            | AWOKEN_SKILL | HIT_BY_CHARGED_KI_BLAST | AWOKEN_AND_BUFFED | HIT_BY_HEAVY_SMASH
            | HIT_BY_CHARGED_ATTACK | AFTERIMAGE | IN_FORM | STRUCK_BY_SUPER..=POSE | THROWING
            | SUPER_USED..=EVASIVE_USED | ENEMY_KO_BY_ALLY..=THREW | HEALTH_LOW
            | HIT_BY_STRIKE_SUPER..=ACTION | HIT_BY_STRIKE_SKILL | HIT_BY_KI_SKILL
            | TARGET_KI_ABOVE | LOW_HEALTH_ULTIMATE | LOW_HEALTH_EVASIVE
            | BOOST_DASHING | TARGET_BOOST_DASHING | ENEMY_COUNT | DURING_LISTED
            | GUARD_WHOLE | DURING_GUARD_BREAK
    );
    if is_on_others(effect) && !(has_condition && imposed::supports(effect)) {
        return false;
    }
    if !is_own(effect) {
        return is_on_others(effect);
    }
    let has_kind = matches!(
        effect.kind,
        0..=6 | kind::KI_AND_STAMINA | kind::KI_AND_STAMINA_SHARE | kind::ALL_GAUGES | kind::GET_UP | kind::REVIVES_ITSELF | kind::SUPER_ARMOR..=kind::STAMINA_ARMOR
            | kind::FREE_KI..=kind::FREE_COSTS | kind::AGAINST_POISONED | kind::STAMINA_COST | kind::CHARGED_KI_BLAST
            | kind::TAUNT | kind::KEEPS_TARGET | kind::KI_BACK | kind::GUARD_BREAK_TIME | kind::HEALTH_ONCE..=kind::STAMINA_SHARE_ONCE
            | kind::NO_GUARD | kind::NO_SUPERS..=kind::NO_SKILLS | kind::NO_AWOKEN
            | kind::NO_STATUSES | kind::NO_HOLDS | kind::NO_SLEEP | kind::SLEEP | kind::FREEZE
            | kind::KAMEHAMEHA_TAKEN | kind::AGAINST_SAME_GENDER | kind::AGAINST_OTHER_GENDER
            | kind::PLAIN_KI_BLAST | kind::UNSEEN | kind::HOLDS_HITS | kind::PER_ENEMY | kind::ALL_ONCE
    );
    // The game does not look at the condition of these.
    has_condition && has_kind || is_survival(effect)
}

fn works_always(effect: &SoulEffect) -> bool {
    matches!(effect.condition, condition::ALWAYS | condition::FROM_START)
}

fn is_survival(effect: &SoulEffect) -> bool {
    matches!(
        effect.kind,
        effect_kind::SURVIVE | effect_kind::SURVIVE_SHARE
    )
}

/// Allies would get the effects of the whole team as well, but there are none
/// in the engine's battles.
fn is_own(effect: &SoulEffect) -> bool {
    matches!(effect.target, target::OWN | target::TEAM | target::EVERYONE)
}

fn condition_of(hit: SpecialHit) -> i32 {
    match hit {
        SpecialHit::ChargedKiBlast => condition::CHARGED_KI_BLAST_HIT,
        SpecialHit::HeavySmash => condition::HEAVY_SMASH_HIT,
        SpecialHit::ChargedAttack => condition::CHARGED_ATTACK_HIT,
    }
}

/// The health, ki and stamina that an effect gives in each frame of its time,
/// if it is of that sort. `most` is how much the fighter can have.
pub(crate) fn gain_per_frame(
    effect: &SoulEffect,
    [health, ki, stamina]: [f32; 3],
) -> Option<[f32; 3]> {
    use effect_kind::*;
    let amount = effect.amount();
    Some(match effect.kind {
        HEALTH => [amount, 0.0, 0.0],
        HEALTH_SHARE => [amount * health, 0.0, 0.0],
        KI => [0.0, amount, 0.0],
        KI_SHARE => [0.0, amount * ki, 0.0],
        STAMINA => [0.0, 0.0, amount],
        STAMINA_SHARE => [0.0, 0.0, amount * stamina],
        KI_AND_STAMINA => [0.0, amount, amount],
        KI_AND_STAMINA_SHARE => [0.0, amount * ki, amount * stamina],
        ALL_GAUGES => [effect.amounts[0], effect.amounts[2], effect.amounts[4]],
        _ => return None,
    })
}

/// Works as long as something is so. That does not use up the times.
pub(crate) fn is_held(condition: i32) -> bool {
    use condition::*;
    matches!(
        condition,
        HEALTH_ABOVE..=STAMINA_BELOW
            | DURING_SUPER..=DURING_EVASIVE
            | MORE_KI_THAN_TARGET
            | LESS_KI_THAN_TARGET
            | AWOKEN_AND_BUFFED
            | IN_FORM
            | THROWING
            | HEALTH_LOW
            | TARGET_KI_ABOVE
            | BOOST_DASHING
            | TARGET_BOOST_DASHING
            | DURING_LISTED
            | GUARD_WHOLE
            | DURING_GUARD_BREAK
    )
}

/// Skills that stand for each other in the values of a condition
/// (0x14005a6d0).
fn groups_of(condition: i32) -> &'static [&'static [i32]] {
    use condition::*;
    match condition {
        SUPER | HIT_BY_SUPER | SUPER_HIT | DURING_SUPER | STRUCK_BY_SUPER | SUPER_USED
        | HELD_AGAINST_SUPER | TARGET_SUPER => &[skills::KAMEHAMEHA_SUPERS, skills::CHARGES],
        ULTIMATE
        | HIT_BY_ULTIMATE
        | ULTIMATE_HIT
        | DURING_ULTIMATE
        | STRUCK_BY_ULTIMATE
        | ULTIMATE_USED
        | HELD_AGAINST_ULTIMATE
        | TARGET_ULTIMATE
        | LOW_HEALTH_ULTIMATE => &[skills::KAMEHAMEHA_ULTIMATES],
        AWOKEN | AWOKEN_SKILL => &[skills::SUPER_SAIYANS],
        _ => &[],
    }
}

/// Whether the effect is about the skill with this number: one of its values,
/// or any if it has none. If all six values belong to one group, any skill of
/// that is meant.
fn is_about(effect: &SoulEffect, number: Option<i32>) -> bool {
    let values = match effect.condition {
        // The health comes first.
        condition::LOW_HEALTH_ULTIMATE | condition::LOW_HEALTH_EVASIVE => &effect.values[2..],
        _ => &effect.values[..],
    };
    if values.iter().all(|v| *v < 0.0) {
        return true;
    }
    let Some(number) = number else {
        return false;
    };
    let has = |group: &&&[i32]| {
        group.contains(&number) && values.iter().all(|v| group.contains(&(*v as i32)))
    };
    groups_of(effect.condition).iter().any(|group| has(&group))
        || values.iter().any(|v| *v >= 0.0 && *v as i32 == number)
}

/// Whether a skill is one of those in the values, whose tenths tell what sort
/// it is (0x140059850). Those of a group stand for each other here as well, if
/// all values of the sort belong to it.
fn is_listed(effect: &SoulEffect, sort: usize, number: i32) -> bool {
    let groups: &[&[i32]] = match sort {
        0 => &[
            skills::KAMEHAMEHA_SUPERS,
            skills::DESTRUCTION_SUPERS,
            skills::CHARGES,
        ],
        1 => &[skills::KAMEHAMEHA_ULTIMATES, skills::DESTRUCTION_ULTIMATES],
        3 => &[skills::SUPER_SAIYANS],
        _ => &[],
    };
    let sort_of = |v: &&f32| **v >= 0.0 && (v.fract() * 10.0).round() as usize == sort;
    let listed: Vec<i32> = (effect.values.iter().filter(sort_of))
        .map(|v| *v as i32)
        .collect();
    let is_in = |group: &&[i32]| {
        !listed.is_empty() && group.contains(&number) && listed.iter().all(|n| group.contains(n))
    };
    listed.contains(&number) || groups.iter().any(is_in)
}

/// Whether the skill strikes a pose, or is an afterimage.
fn is_special(condition: i32, sort: usize, number: i32) -> bool {
    use skills::*;
    let lists: [&[i32]; 3] = match condition {
        condition::POSE => [POSE_SUPERS, POSE_ULTIMATES, POSE_EVASIVES],
        condition::AFTERIMAGE => [AFTERIMAGE_SUPERS, AFTERIMAGE_ULTIMATES, &[]],
        _ => return false,
    };
    lists.get(sort).is_some_and(|list| list.contains(&number))
}

/// Frames until the next hit of the skill counts, by the fraction of the value
/// with its number or of one that means any skill (0x14004cf14).
fn skill_hit_pause(effect: &SoulEffect, number: Option<i32>) -> Option<i32> {
    let about = |v: &&f32| **v < 0.0 || Some(**v as i32) == number;
    let mut fractions = effect.values.iter().filter(about).map(|v| v.abs().fract());
    let last = fractions.rfind(|f| *f > 0.0)?;
    Some((last * 10.0 * 60.0) as i32)
}

impl SoulState {
    pub fn soul(&self) -> &SuperSoul {
        &self.soul
    }

    fn active(&self) -> impl Iterator<Item = (&SoulEffect, &EffectState)> {
        let all = self.soul.effects.iter().zip(&self.effects);
        // Those that only work on others have a count for as long as they do.
        all.filter(|(effect, state)| state.count > 0 && is_own(effect))
    }

    /// The kinds of the effects that work now.
    pub(crate) fn active_kinds(&self) -> impl Iterator<Item = i32> {
        self.active().map(|(effect, _)| effect.kind)
    }

    pub(crate) fn bonus(&self) -> StatBonus {
        self.active()
            .flat_map(|(effect, state)| {
                let bonus = match effect.kind {
                    effect_kind::PER_ENEMY => {
                        let place = self.enemies.clamp(1, effect.amounts.len()) - 1;
                        effect.bonus.times(effect.amounts[place])
                    }
                    _ => effect.bonus,
                };
                (0..state.count).map(move |_| bonus)
            })
            .fold(StatBonus::ZERO, |sum, bonus| sum.plus(bonus))
    }

    pub(crate) fn armor(&self) -> Option<i16> {
        self.active().find_map(|(effect, _)| armor_of(effect.kind))
    }

    /// The factor on the stamina that commands cost.
    pub(crate) fn stamina_cost(&self) -> f32 {
        self.active()
            .filter(|(effect, _)| effect.kind == effect_kind::STAMINA_COST)
            .fold(1.0, |all, (effect, _)| all * effect.amount())
    }

    /// How much more damage this kind of effect does with the skill of this
    /// number (0x1400626d0, 0x14005e6d0).
    fn damage_bonus(&self, kind: i32, number: Option<i32>) -> f32 {
        self.active()
            .filter(|(effect, _)| effect.kind == kind)
            .flat_map(|(effect, state)| {
                let each = effect.values.iter().zip(&effect.amounts);
                each.filter(|(value, _)| **value < 0.0 || Some(**value as i32) == number)
                    .map(|(_, amount)| amount * state.count as f32)
            })
            .sum()
    }

    /// What share of the fighter's own speed fills its revival gauge
    /// (0x140061b74).
    fn revives_itself(&self) -> Option<f32> {
        let mut active = self.active();
        let (effect, _) = active.find(|(e, _)| e.kind == effect_kind::REVIVES_ITSELF)?;
        let share = effect.amount();
        Some(if share == 0.0 { 1.0 } else { share })
    }

    fn keeps_target(&self) -> bool {
        self.active()
            .any(|(e, _)| e.kind == effect_kind::KEEPS_TARGET)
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

    /// What shows on the fighter as long as an effect works, of the Super Soul
    /// and of the race.
    pub fn lasting_vfx(&self) -> [Option<EffectId>; 2] {
        let effects = self.soul.effects.iter().zip(&self.effects);
        let (own, race) = (0, 1);
        let mut shown = [None; 2];
        for (i, (effect, state)) in effects.enumerate() {
            let place = if i < self.own_effects { own } else { race };
            if state.count > 0 && is_own(effect) && shown[place].is_none() {
                shown[place] = effect.lasting_vfx;
            }
        }
        shown
    }

    /// 0x14005e190: the first effect that has a condition, or shows something.
    pub fn icon(&self) -> Option<SoulIcon> {
        let all = self.soul.effects.iter().zip(&self.effects);
        let mut shown = all.take(self.own_effects).filter(|(effect, state)| {
            state.count > 0
                && is_own(effect)
                && (!works_always(effect) || effect.lasting_vfx.is_some())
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
        if state.times == 0 || (is_active && effect.frames.is_none() && !effect.stacks) {
            return None;
        }
        if state.times > 0 && !is_held(effect.condition) {
            state.times -= 1;
        }
        if is_on_others(effect) {
            self.imposing.push(index);
        }
        if !is_own(effect) {
            state.count = u32::from(is_held(effect.condition));
            self.show(index);
            return None;
        }
        if effect.kind == effect_kind::HOLDS_HITS {
            let left = if is_active { state.hits } else { 0 };
            state.hits = left + effect.amount() as i32;
        }
        state.count = if effect.stacks { state.count + 1 } else { 1 };
        state.frames_left = effect.frames.unwrap_or(0.0);
        self.show(index);
        Some(&self.soul.effects[index])
    }

    /// What it leaves a fighter that would be knocked out, if it still can
    /// (0x1400535a0, 0x140052410). Only the first such effect counts.
    fn survive(&mut self, max_health: f32) -> Option<f32> {
        let effects = self.soul.effects.iter().zip(&mut self.effects);
        let (effect, state) = effects.into_iter().find(|(e, _)| is_survival(e))?;
        if state.times <= 0 {
            return None;
        }
        state.times -= 1;
        let health = match effect.kind {
            effect_kind::SURVIVE => effect.amount(),
            _ => effect.amount() * max_health,
        };
        Some(health.max(1.0).min(max_health))
    }

    /// 0x140063760, 0x1401b7690.
    fn show(&mut self, index: usize) {
        if index >= self.own_effects {
            if let vfx @ Some(_) = self.soul.effects[index].start_vfx {
                self.starts += 1;
                self.start_vfx = vfx;
            }
            return;
        }
        self.starts += 1;
        // Of those that start together, the first is seen.
        if self.named != Some(0) || self.start_vfx.is_none() {
            self.start_vfx = self.soul.effects[index].start_vfx;
        }
        self.named = Some(0);
    }

    /// What the effects give in this tick, for the most there can be. Those
    /// whose time is over end; returns whether any did.
    fn tick_effects(&mut self, most: [f32; 3]) -> ([f32; 3], bool) {
        let mut gains = [0.0; 3];
        let mut has_ended = false;
        for (effect, state) in self.soul.effects.iter().zip(&mut self.effects) {
            state.pause = (state.pause - 1).max(0);
            if state.count == 0 || !is_own(effect) {
                continue;
            }
            if effect.kind == effect_kind::HOLDS_HITS && state.hits <= 0 {
                (state.count, state.hits) = (0, 0);
                has_ended = true;
                continue;
            }
            let gain = gain_per_frame(effect, most).unwrap_or_default();
            for (sum, gain) in gains.iter_mut().zip(gain) {
                *sum += gain * state.count as f32;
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
        self.set_souls(Some(soul), None);
    }

    /// The same with the trait of its race ([`Race::trait_item`]), which works
    /// beside it. Either can be missing.
    ///
    /// [`Race::trait_item`]: toki_formats::avatar::Race::trait_item
    pub fn set_souls(&mut self, soul: Option<Arc<SuperSoul>>, race: Option<&SuperSoul>) {
        let own_effects = soul.as_ref().map_or(0, |s| s.effects.len());
        let soul = match (soul, race) {
            (Some(soul), None) => soul,
            (Some(mut soul), Some(race)) => {
                let effects = &mut Arc::make_mut(&mut soul).effects;
                effects.extend_from_slice(&race.effects);
                soul
            }
            (None, Some(race)) => Arc::new(race.clone()),
            (None, None) => return,
        };
        let effects = soul.effects.iter().map(|effect| EffectState {
            times: effect.times,
            count: u32::from(works_always(effect) && is_own(effect)),
            frames_left: effect.frames.unwrap_or(0.0),
            settled: 0,
            pause: 0,
            hits: effect.amount() as i32,
        });
        let base = self.base_stats();
        self.super_soul = Some(Box::new(SoulState {
            effects: effects.collect(),
            soul,
            own_effects,
            base,
            ticks: 0,
            named: None,
            starts: 0,
            start_vfx: None,
            last_slot: -1,
            target_skill: None,
            last_target: None,
            was_full: false,
            used_ki: 0.0,
            ki_counted: false,
            imposing: Vec::new(),
            stopping: Vec::new(),
            last_action: self.mob_action.starts(),
            enemies: 0,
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

    /// Whether the action that plays is a ki blast that was charged: its
    /// command names one of these actions of the ki blast's file (0x14006b740).
    pub(crate) fn fires_charged_ki_blast(&self) -> bool {
        let action = &self.mob_action;
        let first = action.active_bac().base_ids[slot::KI_BLAST];
        let is_ki_blast = action.active_skill_slot() == (slot::KI_BLAST - slot::SKILL0) as i32;
        is_ki_blast && matches!(action.action_id() - first, 11..=13 | 21 | 22)
    }

    /// What the blow of the current action is (0x140064490).
    pub(crate) fn special_blow(&self) -> Option<SpecialHit> {
        /// Forms of the giants, whose actions of these numbers are others.
        const GIANTS: [i16; 2] = [11, 12];
        let is_giant = self.form().is_some_and(|f| GIANTS.contains(&f.kind()));
        match self.mob_action.action_id() {
            460 | 461 if !is_giant => Some(SpecialHit::HeavySmash),
            322 | 332 | 362 | 498 | 499 => Some(SpecialHit::ChargedAttack),
            _ if self.fires_charged_ki_blast() => Some(SpecialHit::ChargedKiBlast),
            _ => None,
        }
    }

    fn ki_blast_number(&self) -> Option<i32> {
        let skills = &self.mob_action.active_bac().skill_info;
        Some(skills[slot::KI_BLAST - slot::SKILL0].as_ref()?.number)
    }

    /// One of the hits that an effect holds has come (0x14004eed0).
    pub(crate) fn soul_held_hit(&mut self) {
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        for (effect, state) in soul.soul.effects.iter().zip(&mut soul.effects) {
            if effect.kind == effect_kind::HOLDS_HITS {
                state.hits = (state.hits - 1).max(0);
            }
        }
    }

    /// Whether both fighters have the same gender. Namekians, the Frieza Race
    /// and some others have none (0x14006b510).
    fn has_gender_of(&self, other: &Self) -> Option<bool> {
        let gender = |f: &Self| {
            f.kin
                .filter(|(race, g)| !matches!(race, 2 | 3) && *g != 0xff)
        };
        Some(gender(self)?.1 == gender(other)?.1)
    }

    /// Whether the skill in `slot` is a Kamehameha (0x14006b390).
    fn uses_kamehameha(&self, slot: i32) -> bool {
        let Some((condition, Some(number))) = self.skill_of(slot) else {
            return false;
        };
        match condition {
            condition::SUPER_HIT => skills::KAMEHAMEHA_SUPERS.contains(&number),
            condition::ULTIMATE_HIT => skills::KAMEHAMEHA_ULTIMATES.contains(&number),
            _ => false,
        }
    }

    /// The lock-on button does nothing.
    pub(crate) fn keeps_target(&self) -> bool {
        self.super_soul().is_some_and(SoulState::keeps_target)
    }

    /// Ki that a skill or another action costs (`Mob::UseKi`, 0x1400df0c0).
    pub(crate) fn use_ki(&mut self, ki: f32) {
        self.ki = (self.ki - ki).max(0.0);
        if let Some(soul) = &mut self.super_soul {
            soul.used_ki = soul.used_ki.max(ki);
        }
    }

    /// Whether what asks for used ki starts. It gets one chance for each use
    /// of a skill (0x140052ab0, 0x14004d2aa).
    fn soul_used_ki(&mut self, rng: &mut EmRandom) {
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        let used = std::mem::take(&mut soul.used_ki);
        if used <= 0.0 || self.stats.ko {
            return;
        }
        let mut starting = Vec::new();
        for (i, effect) in soul.soul.effects.iter().enumerate() {
            let is_asked = effect.condition == condition::KI_USED && used >= effect.values[0];
            if !is_asked || std::mem::replace(&mut soul.ki_counted, true) {
                continue;
            }
            if effect.chance.is_none_or(|c| is_lucky(rng, c)) {
                starting.push(i);
            }
        }
        let back = |i: &usize| {
            let effect = &soul.soul.effects[*i];
            let gives = effect.kind == effect_kind::KI_BACK;
            effect.amounts[0] * used * f32::from(u8::from(gives))
        };
        let back = starting.iter().map(back).sum();
        self.start_effects(&starting);
        self.gain([0.0, back, 0.0]);
    }

    /// Skills cost no ki.
    pub(crate) fn keeps_ki(&self) -> bool {
        self.is_free(free::KI)
    }

    /// Takes health off, and with the last of it knocks the fighter out
    /// (returns `true`) unless its Super Soul stops that (`Mob::vf61`,
    /// 0x1400c7000).
    pub(crate) fn take_damage(
        &mut self,
        amount: f32,
        recover_rate: f32,
        clears_recoverable: bool,
    ) -> bool {
        let was_ko = self.stats.ko;
        let is_ko = self.stats.apply_damage(
            &mut self.health,
            self.max_health,
            amount,
            recover_rate,
            clears_recoverable,
        );
        if !is_ko || was_ko {
            return is_ko;
        }
        let soul = self.super_soul.as_mut();
        let Some(health) = soul.and_then(|s| s.survive(self.max_health)) else {
            return true;
        };
        self.stats.ko = false;
        self.health = health;
        self.soul_event(condition::SURVIVED, None);
        false
    }

    /// Something happened to the fighter that can set its Super Soul off
    /// (0x14004e100). `value` is the number of the skill, if it is about one.
    pub(crate) fn soul_event(&mut self, condition: i32, value: Option<i32>) {
        // Most do not count for a fighter that is out.
        if self.stats.ko
            && !matches!(
                condition,
                condition::OWN_KO | condition::KNOCKED_OUT | condition::ANY_ALLY_KO
            )
        {
            return;
        }
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        let waits = condition == condition::JUST_GUARD;
        let effects = soul.soul.effects.iter().zip(&mut soul.effects).enumerate();
        let starting: Vec<usize> = effects
            .filter(|(_, (effect, _))| effect.condition == condition)
            // The values of the others are not about skills.
            .filter(|(_, (effect, _))| value.is_none() || is_about(effect, value))
            .filter_map(|(i, (effect, state))| {
                (!waits || state.take_turn(effect.values[1] as i32)).then_some(i)
            })
            .collect();
        self.start_effects(&starting);
    }

    /// Starts the effects that `is_meant` is true for.
    fn start_where(&mut self, is_meant: impl Fn(&SoulEffect) -> bool) {
        let Some(soul) = &self.super_soul else {
            return;
        };
        if self.stats.ko {
            return;
        }
        let effects = soul.soul.effects.iter().enumerate();
        let starting: Vec<usize> = effects
            .filter(|(_, effect)| is_meant(effect))
            .map(|(i, _)| i)
            .collect();
        self.start_effects(&starting);
    }

    /// A skill of this fighter starts (0x140058480). `sort` is 0 for a super, 1
    /// for an ultimate, 2 for an evasive and 3 for an awoken skill.
    fn skill_started(&mut self, sort: usize, number: Option<i32>) {
        use condition::*;
        const USED: [&[i32]; 4] = [
            &[SUPER, SUPER_USED],
            &[ULTIMATE, ULTIMATE_USED],
            &[EVASIVE, EVASIVE_USED],
            &[AWOKEN_SKILL],
        ];
        let health = self.health / self.max_health * 100.0;
        self.start_where(|effect| match effect.condition {
            POSE | AFTERIMAGE => {
                number.is_some_and(|number| is_special(effect.condition, sort, number))
            }
            LOW_HEALTH_ULTIMATE | LOW_HEALTH_EVASIVE => {
                let asked = (effect.condition - LOW_HEALTH_ULTIMATE) as usize + 1;
                asked == sort && health <= effect.values[1] && is_about(effect, number)
            }
            condition => USED[sort].contains(&condition) && is_about(effect, number),
        });
    }

    /// The skill in `slot` of the attacker hit this fighter, guarded or not,
    /// and `special` is what else the hit was (0x1400504d0).
    fn hit_by(
        &mut self,
        skill: Option<(usize, Option<i32>, u16)>,
        special: Option<SpecialHit>,
        rng: &mut EmRandom,
    ) {
        use condition::*;
        let mut events = Vec::new();
        if let Some((sort, _, kind)) = skill {
            let at = sort as i32;
            events.extend([HIT_BY_SUPER + at, STRUCK_BY_SUPER + at]);
            if !self.stats.is_stamina_broken() {
                events.push(HELD_AGAINST_SUPER + at);
            }
            // `SkillSpec::kind`: 0 and 9 strike, 1 and 10 are ki blasts.
            events.extend(match (sort, kind) {
                (0, 0) => vec![HIT_BY_STRIKE_SUPER, HIT_BY_STRIKE_SKILL],
                (0, 1) => vec![HIT_BY_KI_SUPER, HIT_BY_KI_SKILL],
                (1, 0) => vec![HIT_BY_STRIKE_ULTIMATE, HIT_BY_STRIKE_SKILL],
                (1, 1) => vec![HIT_BY_KI_ULTIMATE, HIT_BY_KI_SKILL],
                (2, 9) => vec![HIT_BY_STRIKE_SKILL],
                (2, 10) => vec![HIT_BY_KI_SKILL],
                _ => vec![],
            });
        }
        events.extend(special.map(|hit| match hit {
            SpecialHit::ChargedKiBlast => HIT_BY_CHARGED_KI_BLAST,
            SpecialHit::HeavySmash => HIT_BY_HEAVY_SMASH,
            SpecialHit::ChargedAttack => HIT_BY_CHARGED_ATTACK,
        }));
        let number = skill.and_then(|(_, number, _)| number);
        let Some(soul) = self.super_soul.as_mut().filter(|_| !self.stats.ko) else {
            return;
        };
        let mut starting = Vec::new();
        let effects = soul.soul.effects.iter().zip(&mut soul.effects);
        for (i, (effect, state)) in effects.enumerate() {
            let is_asked = events.contains(&effect.condition);
            if !is_asked || skill.is_some() && !is_about(effect, number) {
                continue;
            }
            let waits = matches!(
                effect.condition,
                HIT_BY_KI_SUPER | HIT_BY_KI_ULTIMATE | HIT_BY_STRIKE_SKILL | HIT_BY_KI_SKILL
            );
            // It waits even if it does not start by chance.
            let counts = !waits || state.take_turn(effect.values[1] as i32);
            if counts && effect.chance.is_none_or(|c| is_lucky(rng, c)) {
                starting.push(i);
            }
        }
        self.start_effects(&starting);
    }

    /// This fighter hit someone.
    fn special_hit(&mut self, hit: SpecialHit) {
        let waits = match hit {
            SpecialHit::ChargedKiBlast => self.ki_blast_number() == Some(RAPID_KI_BLAST),
            SpecialHit::HeavySmash => false,
            SpecialHit::ChargedAttack => true,
        };
        self.hit_event(condition_of(hit), |effect| {
            Some(waits.then_some(effect.values[1] as i32))
        });
    }

    /// A hit of this fighter took health, guarded or not (0x14004e5f0).
    fn did_damage(&mut self, damage: f32) {
        self.hit_event(condition::DID_DAMAGE, |effect| {
            (damage >= effect.values[0]).then_some(None)
        });
    }

    /// The same if the skill in `slot` hit someone, guarded or not.
    fn skill_hit(&mut self, slot: i32) {
        let Some((condition, number)) = self.skill_of(slot) else {
            return;
        };
        self.hit_event(condition, |effect| {
            is_about(effect, number).then(|| skill_hit_pause(effect, number))
        });
    }

    /// The condition of hitting someone with the skill in `slot`, and the
    /// skill's number.
    fn skill_of(&self, slot: i32) -> Option<(i32, Option<i32>)> {
        let condition = match slot {
            0..=3 => condition::SUPER_HIT,
            4 | 5 => condition::ULTIMATE_HIT,
            6 => condition::EVASIVE_HIT,
            _ => return None,
        };
        let info = self.mob_action.bac().skill_info[slot as usize].as_ref();
        Some((condition, info.map(|i| i.number)))
    }

    /// An event of hitting someone. `pause` tells whether it is about an
    /// effect, and if that then waits, for how many frames.
    fn hit_event(&mut self, condition: i32, pause: impl Fn(&SoulEffect) -> Option<Option<i32>>) {
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        let mut starting = Vec::new();
        for i in 0..soul.effects.len() {
            let effect = &soul.soul.effects[i];
            let state = &mut soul.effects[i];
            if effect.condition != condition {
                continue;
            }
            let Some(pause) = pause(effect) else {
                continue;
            };
            if pause.is_some_and(|frames| !state.take_turn(frames)) {
                continue;
            }
            starting.push(i);
        }
        self.start_effects(&starting);
    }

    /// The effects on others that have started and that have ended, and their
    /// soul.
    pub(crate) fn take_imposing(&mut self) -> Option<(Arc<SuperSoul>, Vec<usize>, Vec<usize>)> {
        let soul = self.super_soul.as_mut()?;
        let starting = std::mem::take(&mut soul.imposing);
        let stopping = std::mem::take(&mut soul.stopping);
        let is_any = !starting.is_empty() || !stopping.is_empty();
        is_any.then(|| (Arc::clone(&soul.soul), starting, stopping))
    }

    fn start_effects(&mut self, which: &[usize]) {
        let mut has_started = false;
        for &index in which {
            let Some(effect) = self.super_soul.as_mut().and_then(|s| s.start(index)) else {
                continue;
            };
            has_started = true;
            let (kind, amount) = (effect.kind, effect.amount());
            let [_, _, ki, _, stamina, _] = effect.amounts;
            let frames = effect.frames.unwrap_or(0.0);
            if self.stats.ko {
                continue;
            }
            match kind {
                effect_kind::HEALTH_ONCE => self.gain([amount, 0.0, 0.0]),
                effect_kind::HEALTH_SHARE_ONCE => {
                    self.gain([amount * self.max_health, 0.0, 0.0]);
                }
                effect_kind::KI_ONCE => self.gain([0.0, amount, 0.0]),
                effect_kind::KI_SHARE_ONCE => self.gain([0.0, amount * self.max_ki, 0.0]),
                effect_kind::STAMINA_ONCE => self.gain([0.0, 0.0, amount]),
                effect_kind::STAMINA_SHARE_ONCE => {
                    self.gain([0.0, 0.0, amount * self.max_stamina]);
                }
                effect_kind::ALL_ONCE => self.gain([amount * self.max_health, ki, stamina]),
                effect_kind::TAUNT => {
                    self.taunts.own = Some(Taunt {
                        everyone: true,
                        frames,
                        once: true,
                    });
                }
                effect_kind::GUARD_BREAK_TIME => self.stats.stamina_break_extra += amount,
                effect_kind::SLEEP | effect_kind::FREEZE => self.hit_itself(kind),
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
    /// and after the fight, and `enemies` is how many are not out.
    pub(crate) fn tick_super_soul(
        &mut self,
        is_fighting: bool,
        target: Option<SoulTarget>,
        enemies: usize,
    ) {
        let slot = self.mob_action.active_skill_slot();
        let is_broken = self.stats.is_stamina_broken();
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        soul.named = soul.named.map(|t| t + 1).filter(|t| *t < NAME_TICKS);
        soul.ticks += u32::from(is_fighting);
        let new_slot = std::mem::replace(&mut soul.last_slot, slot) != slot;
        // 0x1400583a0.
        let seen = target.map(|t| t.skill.map(|skill| (t.index, skill)));
        let new_target_skill = seen
            .filter(|seen| *seen != std::mem::replace(&mut soul.target_skill, *seen))
            .flatten();
        let seen = target.map(|t| t.index).filter(|_| is_fighting);
        let is_newly_locked = std::mem::replace(&mut soul.last_target, seen) != seen;
        soul.ki_counted &= slot >= 0;
        let is_newly_broken = !std::mem::replace(&mut soul.was_broken, is_broken) && is_broken;

        let starts = self.mob_action.starts();
        let new_action = std::mem::replace(&mut soul.last_action, starts) != starts;
        // Without any left it stays as it was.
        let new_count = enemies > 0 && std::mem::replace(&mut soul.enemies, enemies) != enemies;

        if let Some((sort, number)) = self.sort_of_skill(slot).filter(|_| new_slot) {
            self.skill_started(sort, number);
        }
        if new_action {
            let id = self.mob_action.action_id();
            self.start_where(|e| e.condition == condition::ACTION && is_about(e, Some(id)));
        }
        if new_count {
            self.soul_event(condition::ENEMY_COUNT, None);
            self.update_soul_stats();
        }
        if let Some((_, (during, number))) = new_target_skill {
            let kind = used(during) - condition::SUPER;
            self.soul_event(condition::TARGET_SUPER + kind, number);
        }
        if is_newly_locked && seen.is_some() {
            self.soul_event(condition::LOCKED_ON, None);
        }
        if new_slot && self.fires_charged_ki_blast() {
            self.soul_event(condition::CHARGED_KI_BLAST, None);
        }
        if is_newly_broken {
            self.soul_event(condition::GUARD_BROKEN, None);
        }
        if self.stats.ko {
            self.stay_out();
        }
        let (starting, has_ended) = self.watch_conditions(is_fighting, target);
        self.start_effects(&starting);

        let most = [self.max_health, self.max_ki, self.max_stamina];
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        let (gains, is_over) = soul.tick_effects(most);
        let rate = soul.revives_itself().filter(|_| is_fighting);
        if !self.stats.ko {
            self.gain(gains);
        } else if let Some(rate) = rate {
            // 0x1400eb3b0: allies near it would add to this.
            let stats = &mut self.stats;
            stats.revival = (stats.revival + rate * stats.revive_speed).min(stats.revive_energy);
        }
        if has_ended || is_over {
            self.update_soul_stats();
        }
    }

    /// What works while the fighter is out. The game fires this event all the
    /// time, so an effect with a time only runs down once it has no times left.
    fn stay_out(&mut self) {
        let Some(soul) = &mut self.super_soul else {
            return;
        };
        for (effect, state) in soul.soul.effects.iter().zip(&mut soul.effects) {
            let goes_on = state.count > 0 && state.times < 0;
            if effect.condition == condition::KNOCKED_OUT && goes_on {
                state.frames_left = effect.frames.unwrap_or(0.0);
            }
        }
        if !(soul.soul.effects.iter().zip(&soul.effects))
            .any(|(e, s)| e.condition == condition::KNOCKED_OUT && s.count > 0)
        {
            self.soul_event(condition::KNOCKED_OUT, None);
        }
    }

    /// What sort of skill is in `slot`, as in [`Self::skill_started`], and its
    /// number.
    fn sort_of_skill(&self, slot: i32) -> Option<(usize, Option<i32>)> {
        const AWOKEN: i32 = AWOKEN_SLOT as i32;
        let sort = match slot {
            0..=3 => 0,
            4 | 5 => 1,
            6 => 2,
            AWOKEN => 3,
            _ => return None,
        };
        let info = self.mob_action.active_bac().skill_info[slot as usize].as_ref();
        Some((sort, info.map(|i| i.number)))
    }

    fn is_boost_dashing(&self) -> bool {
        self.state.id == MobStateId::BoostDash && DASHES.contains(&self.mob_action.action_id())
    }

    /// The number of the ultimate that plays.
    pub(crate) fn ultimate_in_use(&self) -> Option<i32> {
        let (during, number) = self.skill_in_use()?;
        number.filter(|_| during == condition::DURING_ULTIMATE)
    }

    /// The condition of using the skill that plays, and the skill's number.
    fn skill_in_use(&self) -> Option<SkillInUse> {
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
        target: Option<SoulTarget>,
    ) -> (Vec<usize>, bool) {
        use condition::*;
        let alive = !self.stats.ko;
        let unbroken = alive && !self.stats.is_stamina_broken();
        let health = self.health / self.max_health * 100.0;
        let ki = self.ki / self.max_ki * 100.0;
        let stamina = self.stamina / self.max_stamina * 100.0;
        let own_ki = self.ki;
        let skill = self.skill_in_use();
        let listed = self.sort_of_skill(self.mob_action.active_skill_slot());
        let is_broken = self.stats.is_stamina_broken();
        let is_dashing = self.is_boost_dashing();
        let is_throwing = THROWS.contains(&self.mob_action.action_id());
        let form = self.form().map(|f| f32::from(f.kind()));
        let has_both = form.is_some() && self.buffs().is_some();
        let mut starting = Vec::new();
        let mut has_ended = false;
        let Some(soul) = &mut self.super_soul else {
            return (starting, has_ended);
        };
        let ticks = soul.ticks;
        let target_ki = target.map(|t| t.ki);
        let was_full = soul.was_full;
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
                TARGET_HEALTH_BELOW => {
                    let is_low = target.is_some_and(|t| t.health <= value);
                    if alive && is_low && state.count == 0 && is_fighting {
                        starting.push(i);
                    }
                    continue;
                }
                // 0x140058b3a. Counts again once the ki was below that.
                KI_FULL => {
                    let is_full = ki >= value;
                    if alive && is_full && !was_full {
                        starting.push(i);
                    }
                    soul.was_full = is_full && (was_full || alive);
                    continue;
                }
                HEALTH_ABOVE => health >= value,
                KI_ABOVE => ki >= value,
                STAMINA_ABOVE => unbroken && stamina >= value,
                HEALTH_BELOW | HEALTH_LOW => alive && health <= value,
                AWOKEN_AND_BUFFED => has_both,
                IN_FORM => form == Some(value),
                THROWING => is_throwing,
                TARGET_KI_ABOVE => target.is_some_and(|t| t.ki_share >= value),
                BOOST_DASHING => is_dashing,
                TARGET_BOOST_DASHING => target.is_some_and(|t| t.is_dashing),
                DURING_LISTED => {
                    listed.is_some_and(|(sort, n)| n.is_some_and(|n| is_listed(effect, sort, n)))
                }
                GUARD_WHOLE => alive && !is_broken,
                DURING_GUARD_BREAK => alive && is_broken,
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
                if i >= soul.own_effects && effect.kind == effect_kind::HEALTH_SHARE {
                    state.pause = state.pause.max(i32::from(SETTLE_TICKS));
                }
                has_ended |= state.count > 0;
                if state.count > 0 && is_on_others(effect) {
                    soul.stopping.push(i);
                }
                state.count = 0;
                continue;
            }
            state.settled = state.settled.saturating_add(1);
            let on_health = matches!(effect.condition, HEALTH_ABOVE | HEALTH_BELOW);
            let heals = matches!(effect.kind, effect_kind::HEALTH | effect_kind::HEALTH_SHARE);
            // One that ended because it healed enough rests first (0x14005cb48).
            let rests = i >= soul.own_effects && state.pause > 0;
            let is_settled = !on_health || heals || state.settled >= SETTLE_TICKS;
            if state.count == 0 && is_settled && !rests && state.times != 0 {
                starting.push(i);
            }
        }
        (starting, has_ended)
    }
}

/// The game's own rounding: 20 is 21 of 100.
fn is_lucky(rng: &mut EmRandom, chance: i32) -> bool {
    (rng.next_u32() % 100) as i32 <= chance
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
    pub(crate) fn soul_target_of(&self, index: usize) -> Option<SoulTarget> {
        let index = self.lock_target_of(index)?;
        let target = &self.fighters[index];
        Some(SoulTarget {
            index,
            health: target.health / target.max_health * 100.0,
            ki: target.ki,
            ki_share: target.ki / target.max_ki * 100.0,
            is_dashing: target.is_boost_dashing(),
            skill: target.skill_in_use(),
        })
    }

    /// The factor on the damage of a hit from what the Super Souls of both have
    /// for it. The bonuses add up (0x140064490, 0x1400646f0).
    pub(crate) fn soul_damage_rate(&self, attacker: usize, victim: usize, hit: SoulHit) -> f32 {
        use effect_kind::*;
        const KI_BLAST: i32 = (slot::KI_BLAST - slot::SKILL0) as i32;
        let (attacker, victim) = (&self.fighters[attacker], &self.fighters[victim]);
        let number = match hit.slot {
            KI_BLAST => attacker.ki_blast_number(),
            slot => attacker.skill_of(slot).and_then(|(_, number)| number),
        };
        let mut rate = 1.0;
        if matches!(hit.slot, 4 | 5) {
            rate += attacker.item_ultimate_damage(number);
        }
        if let Some(soul) = attacker.super_soul() {
            let same_gender = attacker.has_gender_of(victim);
            let kinds = [
                (CHARGED_KI_BLAST, hit.is_charged && !hit.is_guarded),
                (PLAIN_KI_BLAST, hit.slot == KI_BLAST && !hit.is_charged),
                (AGAINST_POISONED, victim.statuses.is_poisoned()),
                (AGAINST_SAME_GENDER, same_gender == Some(true)),
                (AGAINST_OTHER_GENDER, same_gender == Some(false)),
            ];
            for (kind, _) in kinds.into_iter().filter(|(_, is_so)| *is_so) {
                rate += soul.damage_bonus(kind, number);
            }
        }
        if let Some(soul) = victim
            .super_soul()
            .filter(|_| attacker.uses_kamehameha(hit.slot))
        {
            rate += soul.damage_bonus(KAMEHAMEHA_TAKEN, number);
        }
        rate.max(0.0)
    }

    /// Tells the Super Souls what this tick's hits did, and who got back up.
    /// `was_ko` is who was out before it.
    pub(crate) fn tell_super_souls(&mut self, was_ko: &[bool]) {
        for fighter in &mut self.fighters {
            fighter.soul_used_ki(&mut self.rng);
        }
        for i in 0..self.fighters.len() {
            if std::mem::take(&mut self.fighters[i].powered_up) {
                let team = self.fighters[i].team;
                for enemy in self.fighters.iter_mut().filter(|f| f.team != team) {
                    enemy.soul_event(condition::ENEMY_REINFORCEMENT, None);
                }
            }
        }
        for i in 0..self.fighters.len() {
            self.impose_souls(i, None);
        }
        for i in 0..self.resolved_hits.len() {
            let hit = &self.resolved_hits[i];
            if hit.just_guarded {
                let victim = hit.victim;
                self.fighters[victim].soul_event(condition::JUST_GUARD, None);
            }
            let hit = &self.resolved_hits[i];
            let (attacker, victim) = (hit.attacker, hit.victim);
            let (special, slot, damage) = (hit.special, hit.skill_slot, hit.damage);
            let is_throw = hit.next_state == Some(MobStateId::LockSkillDamage);
            let by = &self.fighters[attacker];
            let skill = by.skill_of(slot).map(|(condition, number)| {
                let info = by.mob_action.bac().skill_info[slot as usize].as_ref();
                let sort = (condition - condition::SUPER_HIT) as usize;
                (sort, number, info.map_or(0, |i| i.kind))
            });
            self.fighters[victim].hit_by(skill, special, &mut self.rng);
            self.impose_souls(victim, Some(attacker));
            let fighter = &mut self.fighters[attacker];
            fighter.skill_hit(slot);
            fighter.did_damage(damage);
            if let Some(hit) = special {
                fighter.special_hit(hit);
            }
            // 0x1400c7350: throws of this kind are something else.
            let command = fighter.command.buffered_result().resolved;
            if is_throw && command.is_none_or(|c| c.receiver_type != 5) {
                fighter.soul_event(condition::THREW, None);
            }
            self.impose_souls(attacker, Some(victim));
        }
        for (out, &was_ko) in was_ko.iter().enumerate() {
            let fighter = &self.fighters[out];
            let is_ko = fighter.stats.ko;
            if was_ko == is_ko {
                continue;
            }
            let (team, winner) = (fighter.team, fighter.stats.last_attacker);
            if was_ko {
                // 0x1400660c0.
                for (i, other) in self.fighters.iter_mut().enumerate() {
                    let event = match other.team == team {
                        _ if i == out => condition::REVIVED,
                        true => condition::ALLY_REVIVED,
                        false => condition::ENEMY_REVIVED,
                    };
                    other.soul_event(event, None);
                }
                continue;
            }
            self.fighters[out].soul_event(condition::OWN_KO, None);
            let winners = winner.map(|w| self.fighters[w].team).filter(|t| *t != team);
            for (i, other) in self.fighters.iter_mut().enumerate() {
                if i == out {
                    continue;
                } else if other.team == team {
                    other.soul_event(condition::ALLY_KO, None);
                    other.soul_event(condition::ANY_ALLY_KO, None);
                } else if winner == Some(i) {
                    other.soul_event(condition::ENEMY_KO, None);
                } else if winners == Some(other.team) {
                    other.soul_event(condition::ENEMY_KO_BY_ALLY, None);
                }
            }
        }
        for i in 0..self.fighters.len() {
            self.impose_souls(i, None);
        }
    }
}

impl Checksum for SoulState {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            soul,
            own_effects,
            base,
            effects,
            ticks,
            named,
            starts,
            start_vfx,
            last_slot,
            was_broken,
            target_skill,
            last_target,
            was_full,
            used_ki,
            ki_counted,
            imposing: _, // empty between ticks
            stopping: _,
            last_action,
            enemies,
        } = self;
        soul.id.checksum(h);
        own_effects.checksum(h);
        hash_stats(base, h);
        for state in effects {
            let EffectState {
                times,
                count,
                frames_left,
                settled,
                pause,
                hits,
            } = state;
            times.checksum(h);
            count.checksum(h);
            frames_left.checksum(h);
            u32::from(*settled).checksum(h);
            pause.checksum(h);
            hits.checksum(h);
        }
        ticks.checksum(h);
        named.checksum(h);
        starts.checksum(h);
        let vfx = start_vfx.map(|(package, id)| u64::from(package) << 32 | u64::from(id));
        vfx.is_some().checksum(h);
        vfx.unwrap_or(0).checksum(h);
        last_slot.checksum(h);
        was_broken.checksum(h);
        target_skill.map(|(index, _)| index).checksum(h);
        let skill = target_skill.map(|(_, skill)| skill);
        skill.map(|(during, _)| during).checksum(h);
        skill.and_then(|(_, number)| number).checksum(h);
        last_target.checksum(h);
        was_full.checksum(h);
        used_ki.checksum(h);
        ki_counted.checksum(h);
        last_action.checksum(h);
        enemies.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::chara_stats::HitRates;

    use super::*;
    use crate::damage::invuln_type;
    use crate::damage::tests::{build_bdm, combat_world, write_sub};
    use crate::mob_action::{BacSet, SkillInfo, slot};
    use crate::scenario::demo_bac;
    use crate::{PlayerInput, ResolvedHit, Simulation};
    use toki_formats::bdm::damage_type;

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
            chance: None,
            amounts: [0.0; 6],
            target: target::OWN,
            start_vfx: Some((0, 70)),
            lasting_vfx: Some((0, 71)),
            icon: 6,
            bonus: melee(0.1),
            assist: 0.0,
        }
    }

    /// Gives for `seconds`, and changes no stats.
    fn gain(condition: i32, value: f32, kind: i32, amount: f32, seconds: f32) -> SoulEffect {
        SoulEffect {
            kind,
            times: 1,
            frames: Some(seconds * 60.0),
            amounts: [amount, 0.0, 0.0, 0.0, 0.0, 0.0],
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
        assert_eq!(soul(&w).lasting_vfx(), [Some((0, 71)), None]);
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
    fn some_give_ki_and_stamina_or_all_three() {
        let give = |kind, amounts, seconds| {
            let mut e = gain(condition::BATTLE_TIME, 0.0, kind, 0.0, seconds);
            e.amounts = amounts;
            let mut w = world(vec![e]);
            let f = &mut w.fighters[0];
            f.start_effects(&[0]);
            let most = [5000.0, 700.0, 300.0];
            let soul = f.super_soul.as_mut().unwrap();
            let mut sum = [0.0; 3];
            for _ in 0..100 {
                let (gains, _) = soul.tick_effects(most);
                for (s, g) in sum.iter_mut().zip(gains) {
                    *s += g;
                }
            }
            sum.map(|s: f32| (s * 10.0).round() / 10.0)
        };
        use effect_kind::*;
        let two = [5.0, 7.0, 7.0, 7.0, 7.0, 7.0];
        // Without a time they give it once.
        assert_eq!(give(KI_AND_STAMINA, two, 0.0), [0.0, 5.0, 5.0]);
        assert_eq!(give(KI_AND_STAMINA, two, 0.5), [0.0, 150.0, 150.0]);
        let share = [0.1, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(give(KI_AND_STAMINA_SHARE, share, 0.0), [0.0, 70.0, 30.0]);
        let three = [1.0, 0.0, 2.0, 0.0, 3.0, 0.0];
        assert_eq!(give(ALL_GAUGES, three, 1.0), [60.0, 120.0, 180.0]);
    }

    #[test]
    fn commands_can_cost_nothing_for_a_while() {
        let e = gain(
            condition::BATTLE_TIME,
            0.0,
            effect_kind::FREE_COSTS,
            0.0,
            0.5,
        );
        let mut w = world(vec![e]);
        let is_free = |w: &BattleWorld| {
            [free::KI, free::HEALTH, free::STAMINA].map(|what| w.fighters[0].is_free(what))
        };
        wait(&mut w, 2);
        assert_eq!(is_free(&w), [true; 3]);
        assert!(!w.fighters[0].statuses.forbids_skills());
        wait(&mut w, 40);
        assert_eq!(is_free(&w), [false; 3]);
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
        (cost.kind, cost.amounts[0]) = (effect_kind::STAMINA_COST, 0.5);
        let mut free = effect(condition::ALWAYS, -1.0);
        free.kind = effect_kind::FREE_KI;
        let mut w = world(vec![armor, cost, free]);
        wait(&mut w, 1);
        let f = &w.fighters[0];
        assert_eq!(f.armor(), Some(invuln_type::SUPER_ARMOR));
        assert_eq!(f.stamina_cost_rate(), 0.5);
        assert!(f.keeps_ki() && !w.fighters[1].keeps_ki());
    }

    /// Two fighters face to face, the first with this ki blast.
    fn ki_blast_world(number: i32, effects: Vec<SoulEffect>) -> BattleWorld {
        let mut w = world(effects);
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        let bdm = build_bdm(64, |_, _, raw| {
            let normal = damage_type::NORMAL;
            write_sub(raw, normal, 100, 0, 0.0, 0.0, 0, 0, [0.0; 3], 0.0, 0);
        });
        set.chara_bdm = Some(bdm);
        set.slots[slot::KI_BLAST] = Some(demo_bac());
        set.skill_info[slot::KI_BLAST - slot::SKILL0] = Some(SkillInfo {
            number,
            ..Default::default()
        });
        w.fighters[0].set_bac(Arc::new(set));
        w.fighters[1].ki = 200.0;
        w
    }

    /// Fires the ki blast with this action until it hits, and returns the
    /// damage that did.
    fn fire(w: &mut BattleWorld, action: i32) -> f32 {
        let id = w.fighters[0].mob_action.bac().base_ids[slot::KI_BLAST] + action;
        w.fighters[0].change_state(crate::MobStateId::Fw);
        wait(w, 1);
        w.fighters[0].enter_skill(id, &Default::default());
        for _ in 0..40 {
            wait(w, 1);
            if let Some(hit) = w.resolved_hits.first() {
                assert_eq!(hit.special.is_some(), action == 11);
                return hit.damage;
            }
        }
        panic!("no hit");
    }

    #[test]
    fn charged_ki_blasts_grow_stronger_with_each_one() {
        let mut stacks = effect(condition::CHARGED_KI_BLAST, -1.0);
        (stacks.kind, stacks.stacks, stacks.times) = (effect_kind::CHARGED_KI_BLAST, true, 2);
        stacks.amounts[0] = 0.5;
        stacks.bonus = StatBonus::ZERO;
        let mut other = stacks.clone();
        (other.condition, other.values[0]) = (condition::ALWAYS, 1011.0);
        let mut w = ki_blast_world(1010, vec![stacks, other]);
        let plain = fire(&mut w, 0);
        assert!(plain > 0.0);
        assert_eq!(soul(&w).starts().0, 0);
        // The one that sets it off is stronger already.
        for (action, rate) in [(11, 1.5), (11, 2.0), (11, 2.0), (0, 1.0)] {
            assert_eq!(fire(&mut w, action), plain * rate);
        }
    }

    #[test]
    fn charged_ki_blasts_take_ki_from_who_they_hit() {
        let hit = condition::CHARGED_KI_BLAST_HIT;
        let mut drain = gain(hit, -1.0, effect_kind::KI, -50.0, 0.01);
        (drain.times, drain.target) = (2, target::OPPONENT);
        let stronger = effect(hit, -1.0);
        let mut plain = ki_blast_world(1010, vec![stronger.clone()]);
        let mut w = ki_blast_world(1010, vec![drain, stronger]);
        let mut lost = |action| {
            fire(&mut plain, action);
            fire(&mut w, action);
            assert_eq!(tenths(&w), tenths(&plain));
            (plain.fighters[1].ki - w.fighters[1].ki, tenths(&w))
        };
        assert_eq!(lost(0), (0.0, 0));
        assert_eq!(lost(11), (50.0, 1));
        assert_eq!(lost(11), (100.0, 1));
        assert_eq!(lost(11), (100.0, 1));
    }

    #[test]
    fn a_guarded_charged_ki_blast_is_no_event() {
        let mut w = ki_blast_world(1010, vec![effect(condition::CHARGED_KI_BLAST_HIT, -1.0)]);
        let guard = PlayerInput {
            buttons: crate::buttons::GUARD,
            ..Default::default()
        };
        let inputs = [PlayerInput::default(), guard];
        for _ in 0..20 {
            w.step(&inputs);
        }
        let id = w.fighters[0].mob_action.bac().base_ids[slot::KI_BLAST] + 11;
        w.fighters[0].enter_skill(id, &Default::default());
        while w.resolved_hits.is_empty() {
            assert!(w.tick < 60, "no hit");
            w.step(&inputs);
        }
        assert!(w.resolved_hits[0].guarded && w.resolved_hits[0].special.is_none());
        assert_eq!(tenths(&w), 0);
    }

    #[test]
    fn a_rapid_ki_blast_counts_once_in_a_while() {
        let mut stacks = effect(condition::CHARGED_KI_BLAST_HIT, -1.0);
        (stacks.stacks, stacks.times, stacks.values[1]) = (true, 3, 30.0);
        for (number, pairs) in [(RAPID_KI_BLAST, [1, 2]), (1010, [2, 3])] {
            let mut w = ki_blast_world(number, vec![stacks.clone()]);
            w.fighters[0].special_hit(SpecialHit::ChargedKiBlast);
            wait(&mut w, 29);
            w.fighters[0].special_hit(SpecialHit::ChargedKiBlast);
            assert_eq!(tenths(&w), pairs[0]);
            wait(&mut w, 1);
            w.fighters[0].special_hit(SpecialHit::ChargedKiBlast);
            assert_eq!(tenths(&w), pairs[1]);
        }
    }

    /// Hits once with this action of the fighter's own file.
    fn strike(w: &mut BattleWorld, action: i32) -> Option<SpecialHit> {
        w.fighters[0].change_state(crate::MobStateId::Fw);
        wait(w, 1);
        w.fighters[0].enter_skill(action, &Default::default());
        for _ in 0..40 {
            wait(w, 1);
            if let Some(hit) = w.resolved_hits.first() {
                return hit.special;
            }
        }
        panic!("no hit");
    }

    /// With normal attacks of any number, which break the guard.
    fn blow_world(effects: Vec<SoulEffect>) -> BattleWorld {
        let mut w = ki_blast_world(1010, effects);
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        let mut bac = demo_bac();
        bac.entries.resize_with(500, || bac_entry(20));
        set.slots[slot::CHARA] = Some(bac);
        w.fighters[0].set_bac(Arc::new(set));
        w
    }

    fn bac_entry(index: usize) -> toki_formats::bac::BacEntry {
        demo_bac().entries.swap_remove(index)
    }

    #[test]
    fn heavy_smashes_and_charged_attacks_are_told_apart() {
        let heavy = effect(condition::HEAVY_SMASH_HIT, -1.0);
        let mut charged = effect(condition::CHARGED_ATTACK_HIT, -1.0);
        charged.bonus = melee(0.2);
        for (action, special, expected) in [
            (20, None, 0),
            (460, Some(SpecialHit::HeavySmash), 1),
            (461, Some(SpecialHit::HeavySmash), 1),
            (322, Some(SpecialHit::ChargedAttack), 2),
            (499, Some(SpecialHit::ChargedAttack), 2),
        ] {
            let mut w = blow_world(vec![heavy.clone(), charged.clone()]);
            assert_eq!(strike(&mut w, action), special);
            assert_eq!(tenths(&w), expected, "{action}");
        }
    }

    #[test]
    fn a_guard_break_can_last_longer() {
        let mut longer = gain(
            condition::HEAVY_SMASH_HIT,
            -1.0,
            effect_kind::GUARD_BREAK_TIME,
            0.25,
            1.0,
        );
        (longer.times, longer.target) = (-1, target::OPPONENT);
        let broken_for = |effects| {
            let mut w = blow_world(effects);
            strike(&mut w, 460);
            let extra = w.fighters[1].stats.stamina_break_extra;
            let f = &mut w.fighters[1];
            f.stats
                .start_stamina_break(1.0, &mut f.stamina, f.max_stamina);
            let total = f.stats.stamina_break_total;
            f.stats.stamina_break_extra = extra;
            let mut ticks = 0;
            while w.fighters[1].stats.is_stamina_broken() {
                wait(&mut w, 1);
                ticks += 1;
            }
            wait(&mut w, 1);
            assert_eq!(w.fighters[1].stats.stamina_break_extra, 0.0);
            ticks as f32 / total
        };
        assert!((broken_for(vec![]) - 1.0).abs() < 0.03);
        assert!((broken_for(vec![longer]) - 1.25).abs() < 0.03);
    }

    /// An effect of this kind on whoever the soul means.
    fn on_others(target: i32, condition: i32, kind: i32, amount: f32) -> SoulEffect {
        SoulEffect {
            target,
            frames: None,
            ..gain(condition, -1.0, kind, amount, 0.0)
        }
    }

    #[test]
    fn charged_ki_blasts_can_slow_and_poison() {
        for kind in [effect_kind::SLOW, effect_kind::POISON] {
            let hit = condition::CHARGED_KI_BLAST_HIT;
            let mut w = world(vec![on_others(target::OPPONENT, hit, kind, 0.0)]);
            w.fighters[0].special_hit(SpecialHit::ChargedKiBlast);
            w.impose_souls(0, Some(1));
            let statuses = &w.fighters[1].statuses;
            assert_eq!(statuses.is_slowed(), kind == effect_kind::SLOW);
            assert_eq!(statuses.is_poisoned(), kind == effect_kind::POISON);
            assert_eq!(w.fighters[0].statuses, Default::default());
        }
    }

    #[test]
    fn poisoned_opponents_take_more_damage() {
        let mut more = effect(condition::ALWAYS, -1.0);
        (more.kind, more.amounts[0]) = (effect_kind::AGAINST_POISONED, 0.1);
        more.values = [-1.0; 6];
        let mut w = world(vec![more]);
        assert_eq!(w.soul_damage_rate(0, 1, BLOW), 1.0);
        w.fighters[1].poison();
        assert_eq!(w.soul_damage_rate(0, 1, BLOW), 1.1);
    }

    const BLOW: SoulHit = SoulHit {
        slot: -1,
        is_charged: false,
        is_guarded: false,
    };

    /// Always changes damage by a tenth.
    fn damage(kind: i32) -> SoulEffect {
        SoulEffect {
            kind,
            values: [-1.0; 6],
            amounts: [0.1, 0.0, 0.0, 0.0, 0.0, 0.0],
            bonus: StatBonus::ZERO,
            ..effect(condition::ALWAYS, -1.0)
        }
    }

    #[test]
    fn some_do_more_damage_to_one_gender() {
        let mut w = world(vec![damage(effect_kind::AGAINST_SAME_GENDER)]);
        for (kin, other, expected) in [
            (None, None, 1.0),
            (Some((0, 0)), Some((1, 0)), 1.1),
            (Some((0, 0)), Some((1, 1)), 1.0),
            // Namekians have none.
            (Some((0, 0)), Some((2, 0)), 1.0),
            (Some((0, 0xff)), Some((0, 0xff)), 1.0),
        ] {
            (w.fighters[0].kin, w.fighters[1].kin) = (kin, other);
            assert_eq!(w.soul_damage_rate(0, 1, BLOW), expected);
            // It does not matter to who is hit.
            assert_eq!(w.soul_damage_rate(1, 0, BLOW), 1.0);
        }
    }

    /// Puts a skill with this number in the slot of both fighters.
    fn give_skill(w: &mut BattleWorld, slot: usize, number: i32, kind: u16) {
        for f in &mut w.fighters {
            let mut set = BacSet::clone(f.mob_action.bac());
            set.slots[slot::SKILL0 + slot] = Some(demo_bac());
            set.skill_info[slot] = Some(SkillInfo {
                number,
                kind,
                ..Default::default()
            });
            f.set_bac(Arc::new(set));
        }
    }

    #[test]
    fn kamehamehas_can_do_nothing() {
        let mut none = damage(effect_kind::KAMEHAMEHA_TAKEN);
        none.amounts[0] = -1.0;
        let mut w = world(vec![none]);
        let beam = SoulHit { slot: 0, ..BLOW };
        give_skill(&mut w, 0, 1, 1);
        assert_eq!(w.soul_damage_rate(1, 0, beam), 0.0);
        assert_eq!(w.soul_damage_rate(1, 0, BLOW), 1.0);
        assert_eq!(w.soul_damage_rate(0, 1, beam), 1.0);
        give_skill(&mut w, 0, BEAM, 1);
        assert_eq!(w.soul_damage_rate(1, 0, beam), 1.0);
    }

    #[test]
    fn plain_and_charged_ki_blasts_are_apart() {
        let w = world(vec![damage(effect_kind::PLAIN_KI_BLAST)]);
        let blast = SoulHit { slot: 7, ..BLOW };
        let charged = SoulHit {
            is_charged: true,
            ..blast
        };
        assert_eq!(w.soul_damage_rate(0, 1, blast), 1.1);
        assert_eq!(w.soul_damage_rate(0, 1, charged), 1.0);
    }

    #[test]
    fn six_skills_of_a_group_stand_for_all_of_it() {
        let mut six = effect(condition::SUPER, 0.0);
        six.values = [0.0, 1.0, 8.0, 21.0, 53.0, 370.0];
        assert!(is_about(&six, Some(1544)));
        assert!(!is_about(&six, Some(591)));
        six.condition = condition::ULTIMATE;
        assert!(!is_about(&six, Some(1540)));
        (six.condition, six.values[5]) = (condition::SUPER, -1.0);
        assert!(is_about(&six, Some(53)) && !is_about(&six, Some(1544)));

        let mut gods = effect(condition::DURING_LISTED, 0.0);
        gods.values = [410.0, 411.0, 412.0, 1370.0, 1370.1, 2210.1];
        for (sort, number, expected) in [
            (0, 410, true),
            (0, 2211, true),
            (1, 2210, true),
            (1, 410, false),
            (3, 1370, false),
            (0, BEAM, false),
        ] {
            assert_eq!(is_listed(&gods, sort, number), expected, "{sort} {number}");
        }
    }

    #[test]
    fn poses_and_skills_at_low_health_are_events() {
        let mut last = effect(condition::LOW_HEALTH_ULTIMATE, -1.0);
        last.values[1] = 25.0;
        let pose = effect(condition::POSE, -1.0);
        let awoken = effect(condition::AWOKEN_SKILL, 80.0);
        let started = |sort, number, health: f32| {
            let mut w = world(vec![last.clone(), pose.clone(), awoken.clone()]);
            w.fighters[0].health *= health;
            w.fighters[0].skill_started(sort, Some(number));
            [0, 1, 2].map(|i| soul(&w).effects[i].count)
        };
        assert_eq!(started(1, 7, 0.2), [1, 0, 0]);
        assert_eq!(started(1, 7, 0.3), [0, 0, 0]);
        assert_eq!(started(0, 82, 0.2), [0, 1, 0]);
        assert_eq!(started(1, 82, 1.0), [0, 0, 0]);
        assert_eq!(started(3, 80, 1.0), [0, 0, 1]);
    }

    #[test]
    fn hits_of_one_kind_of_skill_are_events() {
        use condition::*;
        let hit = |condition, slot, kind, broken: bool| {
            let mut w = world(vec![effect(condition, -1.0)]);
            give_skill(&mut w, slot, BEAM, kind);
            if broken {
                let f = &mut w.fighters[0];
                f.stats
                    .start_stamina_break(1.0, &mut f.stamina, f.max_stamina);
            }
            w.resolved_hits.push(ResolvedHit {
                attacker: 1,
                victim: 0,
                hit_id: 1,
                bdm_entry_id: 0,
                damage: 1.0,
                guarded: false,
                just_guarded: false,
                guard_broken: false,
                super_armored: false,
                reflected: false,
                ko: false,
                next_state: None,
                special: None,
                skill_slot: slot as i32,
                source: crate::damage::HitSource {
                    slot: slot as i32,
                    is_shot: false,
                    from_behind: false,
                },
            });
            w.tell_super_souls(&[false; 2]);
            soul(&w).effects[0].count == 1
        };
        assert!(hit(HIT_BY_KI_ULTIMATE, 4, 1, false));
        assert!(!hit(HIT_BY_KI_ULTIMATE, 4, 0, false));
        assert!(!hit(HIT_BY_KI_ULTIMATE, 0, 1, false));
        assert!(hit(HIT_BY_KI_SKILL, 0, 1, false) && hit(HIT_BY_KI_SKILL, 6, 10, false));
        assert!(hit(STRUCK_BY_ULTIMATE, 4, 1, true));
        assert!(hit(HELD_AGAINST_ULTIMATE, 4, 1, false));
        assert!(!hit(HELD_AGAINST_ULTIMATE, 4, 1, true));
    }

    #[test]
    fn some_hold_a_few_hits() {
        let mut holds = effect(condition::GUARD_BROKEN, -1.0);
        (holds.kind, holds.amounts[0]) = (effect_kind::HOLDS_HITS, 2.0);
        let mut w = world(vec![holds]);
        let armor = |w: &BattleWorld| w.fighters[0].armor();
        for _ in 0..2 {
            w.fighters[0].soul_event(condition::GUARD_BROKEN, None);
            wait(&mut w, 2);
            assert_eq!(armor(&w), Some(invuln_type::UNBREAKABLE_ARMOR));
            w.fighters[0].soul_held_hit();
            wait(&mut w, 2);
            assert_eq!(armor(&w), Some(invuln_type::UNBREAKABLE_ARMOR));
            w.fighters[0].soul_held_hit();
            wait(&mut w, 1);
            assert_eq!((armor(&w), tenths(&w)), (None, 0));
        }
    }

    #[test]
    fn nobody_locks_on_to_the_unseen() {
        let mut unseen = effect(condition::BATTLE_TIME, 0.0);
        (unseen.kind, unseen.frames) = (effect_kind::UNSEEN, Some(30.0));
        let mut w = world(vec![unseen]);
        w.fighters[1].lock_on = Some(0);
        wait(&mut w, 5);
        assert_eq!((w.fighters[1].lock_on, w.nearest_enemy(1)), (None, None));
        assert!(!w.fighters[0].statuses.forbids_skills());
        wait(&mut w, 40);
        assert_eq!(w.nearest_enemy(1), Some(0));
    }

    #[test]
    fn some_grow_with_the_number_of_enemies() {
        let mut each = effect(condition::ENEMY_COUNT, -1.0);
        (each.kind, each.amounts) = (effect_kind::PER_ENEMY, [1.0, 2.0, 3.0, 3.0, 3.0, 3.0]);
        let mut w = world(vec![each]);
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 1);
        w.fighters.push(w.fighters[1].clone());
        for _ in 0..2 {
            w.step(&[PlayerInput::default(); 3]);
        }
        assert_eq!(tenths(&w), 2);
        w.fighters[2].stats.ko = true;
        w.step(&[PlayerInput::default(); 3]);
        assert_eq!(tenths(&w), 1);
    }

    #[test]
    fn low_health_can_drain_the_others_until_it_is_over() {
        let drain = on_others(
            target::OTHERS,
            condition::HEALTH_LOW,
            effect_kind::HEALTH,
            -5.0,
        );
        let mut low = drain.clone();
        (low.values[0], low.times) = (25.0, -1);
        let mut w = world(vec![low]);
        let full = w.fighters[1].health;
        wait(&mut w, 5);
        assert_eq!(w.fighters[1].health, full);
        w.fighters[0].health *= 0.2;
        let own = w.fighters[0].health;
        wait(&mut w, 10);
        let lost = full - w.fighters[1].health;
        assert!((40.0..=50.0).contains(&lost), "{lost}");
        assert_eq!(w.fighters[0].health, own);
        w.fighters[0].health = w.fighters[0].max_health;
        wait(&mut w, 2);
        let left = w.fighters[1].health;
        wait(&mut w, 5);
        assert_eq!(w.fighters[1].health, left);
        assert_eq!(w.fighters[1].imposed, None);
    }

    #[test]
    fn an_enemy_s_buff_and_an_ally_are_known() {
        let stacks = SoulEffect {
            stacks: true,
            times: 10,
            ..effect(condition::ENEMY_REINFORCEMENT, 1.0)
        };
        let ki = on_others(
            target::ALLIES,
            condition::GUARD_BROKEN,
            effect_kind::KI_ONCE,
            50.0,
        );
        let mut w = world(vec![stacks, ki]);
        for expected in 1..=2 {
            w.fighters[1].powered_up = true;
            wait(&mut w, 1);
            assert_eq!(tenths(&w), expected);
        }
        w.fighters[0].powered_up = true;
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 2);

        let mut ally = w.fighters[1].clone();
        ally.team = w.fighters[0].team;
        w.fighters.push(ally);
        for f in &mut w.fighters {
            f.ki = 100.0;
        }
        w.fighters[0].soul_event(condition::GUARD_BROKEN, None);
        w.impose_souls(0, None);
        let ki = [0, 1, 2].map(|i| w.fighters[i].ki);
        assert_eq!(ki, [100.0, 100.0, 150.0]);
    }

    #[test]
    fn the_guard_and_the_target_s_ki_can_be_watched() {
        let mut w = world(vec![
            effect(condition::GUARD_WHOLE, -1.0),
            effect(condition::TARGET_KI_ABOVE, 80.0),
        ]);
        w.fighters[0].lock_on = Some(1);
        w.fighters[1].ki = 0.0;
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 1);
        w.fighters[1].ki = w.fighters[1].max_ki;
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 2);
        let f = &mut w.fighters[0];
        f.stats
            .start_stamina_break(1.0, &mut f.stamina, f.max_stamina);
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 1);
    }

    #[test]
    fn some_give_shares_of_all_gauges_at_once() {
        let mut all = effect(condition::JUST_GUARD, -1.0);
        (all.kind, all.bonus) = (effect_kind::ALL_ONCE, StatBonus::ZERO);
        all.amounts = [0.1, 0.0, 30.0, 0.0, 20.0, 0.0];
        let mut w = world(vec![all]);
        let f = &mut w.fighters[0];
        (f.health, f.ki, f.stamina) = (1.0, 0.0, 0.0);
        f.soul_event(condition::JUST_GUARD, None);
        assert_eq!(
            (f.health, f.ki, f.stamina),
            (1.0 + f.max_health * 0.1, 30.0, 20.0)
        );
    }

    #[test]
    fn paralysis_can_last_longer() {
        let held_for = |extra: f32| {
            let mut w = world(vec![]);
            let f = &mut w.fighters[1];
            (f.damage.last_bdm_status_time, f.damage.last_bdm_mash) = (20.0, 0.0);
            f.change_state(crate::MobStateId::ParalysisDamage);
            f.statuses.paralysis_extra = extra;
            let mut ticks = 0;
            while w.fighters[1].cur_action() == crate::mob_state::cmn::PARALYZED {
                wait(&mut w, 1);
                ticks += 1;
            }
            assert!(ticks < 200);
            ticks
        };
        let normal = held_for(0.0);
        assert_eq!(held_for(3.0) - normal, 60);
    }

    #[test]
    fn a_soul_can_weaken_the_target_for_a_while() {
        let mut weak = on_others(target::ENEMY, condition::LOCKED_ON, 0, 0.0);
        (weak.bonus, weak.frames) = (melee(-0.1), Some(30.0));
        let mut w = world(vec![weak]);
        let power = |w: &BattleWorld, i: usize| w.fighters[i].stats.attack_scale.basic_melee;
        let before = power(&w, 1);
        wait(&mut w, 2);
        assert!((power(&w, 1) / before - 0.9).abs() < 1e-5);
        assert_eq!(tenths(&w), 0);
        // The name shows, but the icon belongs to the other one.
        assert_eq!((soul(&w).starts().0, soul(&w).icon()), (1, None));
        wait(&mut w, 30);
        assert_eq!(power(&w, 1), before);
        assert_eq!(w.fighters[1].imposed, None);
    }

    #[test]
    fn a_soul_can_reach_all_enemies_or_everyone() {
        for (target, expected) in [(target::ENEMIES, [0, 5, 5]), (target::EVERYONE, [5; 3])] {
            let mut drain = on_others(target, condition::BATTLE_TIME, effect_kind::KI, -1.0);
            (drain.frames, drain.values[0]) = (Some(5.0), 0.01);
            let mut w = world(vec![drain]);
            w.fighters.push(w.fighters[1].clone());
            for f in &mut w.fighters {
                f.ki = 100.0;
            }
            wait(&mut w, 20);
            let lost = [0, 1, 2].map(|i| (100.0 - w.fighters[i].ki).round() as i32);
            assert_eq!(lost, expected);
        }
    }

    #[test]
    fn a_just_guard_can_cost_the_attacker() {
        let drain = on_others(
            target::OPPONENT,
            condition::JUST_GUARD,
            effect_kind::STAMINA,
            -20.0,
        );
        let mut w = world(vec![drain]);
        let before = w.fighters[1].stamina;
        w.fighters[0].soul_event(condition::JUST_GUARD, None);
        w.impose_souls(0, Some(1));
        assert_eq!(w.fighters[1].stamina, before - 20.0);
    }

    #[test]
    fn some_events_wait_before_they_count_again() {
        for condition in [condition::JUST_GUARD, condition::CHARGED_ATTACK_HIT] {
            let mut stacks = effect(condition, -1.0);
            (stacks.stacks, stacks.times, stacks.values[1]) = (true, 3, 30.0);
            let mut w = world(vec![stacks]);
            for (ticks, expected) in [(0, 1), (29, 1), (1, 2)] {
                wait(&mut w, ticks);
                if condition == condition::JUST_GUARD {
                    w.fighters[0].soul_event(condition, None);
                } else {
                    w.fighters[0].special_hit(SpecialHit::ChargedAttack);
                }
                assert_eq!(tenths(&w), expected);
            }
        }
    }

    /// The first fighter's super hits this many ticks after the last time.
    fn beam_hits(w: &mut BattleWorld, ticks: u32) {
        wait(w, ticks);
        w.fighters[0].skill_hit(0);
        w.impose_souls(0, Some(1));
    }

    #[test]
    fn hits_of_a_skill_count_again_after_a_while() {
        // 2.5 seconds.
        let mut stacks = effect(condition::SUPER_HIT, BEAM as f32 + 0.25);
        (stacks.stacks, stacks.times) = (true, 3);
        let mut other = stacks.clone();
        other.values[0] += 1.0;
        let mut w = world(vec![stacks.clone(), other]);
        for (ticks, expected) in [(0, 1), (149, 1), (1, 2), (150, 3), (150, 3)] {
            beam_hits(&mut w, ticks);
            assert_eq!(tenths(&w), expected);
        }
        // Any skill, with the pause in another value.
        (stacks.values[0], stacks.values[5]) = (-1.0, -1.5);
        let mut w = world(vec![stacks.clone()]);
        for (ticks, expected) in [(0, 1), (299, 1), (1, 2)] {
            beam_hits(&mut w, ticks);
            assert_eq!(tenths(&w), expected);
        }
        // Without one, every hit counts.
        stacks.values[5] = -1.0;
        let mut w = world(vec![stacks]);
        for expected in 1..=3 {
            beam_hits(&mut w, 0);
            assert_eq!(tenths(&w), expected);
        }
    }

    #[test]
    fn one_blazing_attack_counts_once() {
        // SSG Vegeta's Super Soul. The skill's hits are about 100 ticks apart.
        let mut stacks = effect(condition::SUPER_HIT, 1580.25);
        (stacks.stacks, stacks.times, stacks.values[1]) = (true, 3, 1583.25);
        for number in [1580, 1583] {
            let mut w = world(vec![stacks.clone()]);
            let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
            set.skill_info[0].as_mut().unwrap().number = number;
            w.fighters[0].set_bac(Arc::new(set));
            for (ticks, expected) in [(0, 1), (100, 1), (300, 2), (100, 2)] {
                beam_hits(&mut w, ticks);
                assert_eq!(tenths(&w), expected);
            }
        }
    }

    #[test]
    fn hits_of_a_skill_take_health_and_ki() {
        let hit = condition::SUPER_HIT;
        let hurts = gain(hit, BEAM as f32, effect_kind::HEALTH_SHARE_ONCE, -0.1, 0.01);
        let mut drain = gain(hit, BEAM as f32, effect_kind::KI, -200.0, 0.01);
        (drain.times, drain.target) = (-1, target::OPPONENT);
        let mut w = world(vec![hurts, drain]);
        w.fighters[1].ki = 300.0;
        let (health, most) = (w.fighters[0].health, w.fighters[0].max_health);
        beam_hits(&mut w, 0);
        assert_eq!(w.fighters[0].health, health - most * 0.1);
        assert_eq!(w.fighters[1].ki, 100.0);
    }

    #[test]
    fn a_blocked_skill_counts_but_a_plain_blow_does_not() {
        for (slot, is_guarding, expected) in [(0, false, 1), (0, true, 1), (-1, false, 0)] {
            let mut w = blow_world(vec![effect(condition::SUPER_HIT, -1.0)]);
            if slot == 0 {
                let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
                set.skill_bdm[0] = set.chara_bdm.clone();
                w.fighters[0].set_bac(Arc::new(set));
            }
            let guard = PlayerInput {
                buttons: if is_guarding {
                    crate::buttons::GUARD
                } else {
                    0
                },
                ..Default::default()
            };
            let inputs = [PlayerInput::default(), guard];
            for _ in 0..20 {
                w.step(&inputs);
            }
            let bases = w.fighters[0].mob_action.bac().base_ids;
            let id = if slot == 0 { bases[slot::SKILL0] } else { 330 };
            w.fighters[0].enter_skill(id, &Default::default());
            while w.resolved_hits.is_empty() {
                assert!(w.tick < 80, "no hit");
                w.step(&inputs);
            }
            assert_eq!(w.resolved_hits[0].guarded, is_guarding);
            assert_eq!(w.resolved_hits[0].skill_slot, slot);
            assert_eq!(tenths(&w), expected);
        }
    }

    #[test]
    fn being_hit_by_a_skill_is_an_event() {
        let effects = vec![effect(condition::HIT_BY_ULTIMATE, -1.0)];
        for (slot, expected) in [(0, 0), (4, 1), (5, 1), (6, 0), (-1, 0)] {
            for is_out in [false, true] {
                let mut w = blow_world(vec![]);
                strike(&mut w, 330);
                let soul = SuperSoul {
                    id: 440,
                    name: String::new(),
                    effects: effects.clone(),
                };
                w.fighters[1].set_super_soul(Arc::new(soul));
                w.fighters[1].stats.ko = is_out;
                w.resolved_hits[0].skill_slot = slot;
                w.tell_super_souls(&[false, is_out]);
                let count = w.fighters[1].super_soul().unwrap().effects[0].count;
                assert_eq!(count, if is_out { 0 } else { expected });
            }
        }
    }

    #[test]
    fn a_skill_of_the_target_counts_once() {
        let mut any = effect(condition::TARGET_SUPER, -1.0);
        any.stacks = true;
        let mut other = any.clone();
        other.values[0] = 7.0;
        let ultimate = effect(condition::TARGET_ULTIMATE, -1.0);
        let mut w = world(vec![any, other, ultimate]);
        let bac = w.fighters[0].mob_action.bac().clone();
        let first = bac.base_ids[slot::SKILL0];
        w.fighters[1].set_bac(bac);
        // The fighter's own skill is none of the target's.
        w.fighters[0].lock_on = Some(1);
        w.fighters[0].enter_skill(first, &Default::default());
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 0);
        w.fighters[0].change_state(crate::MobStateId::Fw);

        w.fighters[1].enter_skill(first, &Default::default());
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 1);
        // Looking away and back does not make it another use.
        w.fighters[0].lock_on = None;
        wait(&mut w, 2);
        w.fighters[0].lock_on = Some(1);
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 1);

        w.fighters[1].change_state(crate::MobStateId::Fw);
        wait(&mut w, 2);
        // Without a target nothing is seen.
        w.fighters[0].lock_on = None;
        w.fighters[1].enter_skill(first, &Default::default());
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 1);
        w.fighters[0].lock_on = Some(1);
        wait(&mut w, 2);
        assert_eq!(tenths(&w), 2);
    }

    #[test]
    fn a_weak_target_is_an_event() {
        let mut w = world(vec![effect(condition::TARGET_HEALTH_BELOW, 25.0)]);
        w.fighters[0].lock_on = Some(1);
        w.fighters[1].health = w.fighters[1].max_health * 0.26;
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 0);
        w.fighters[1].health = w.fighters[1].max_health * 0.25;
        w.fighters[0].lock_on = None;
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 0);
        w.fighters[0].lock_on = Some(1);
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 1);
        // It goes on even if the target gets better.
        w.fighters[1].health = w.fighters[1].max_health;
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 1);
    }

    #[test]
    fn ki_filling_up_is_an_event_each_time() {
        let mut full = effect(condition::KI_FULL, 100.0);
        full.frames = Some(10.0);
        let mut w = world(vec![full]);
        w.fighters[0].ki = 0.0;
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 0);
        for _ in 0..2 {
            w.fighters[0].ki = w.fighters[0].max_ki;
            wait(&mut w, 5);
            assert_eq!(tenths(&w), 1);
            // Staying full does not start it over.
            wait(&mut w, 20);
            assert_eq!(tenths(&w), 0);
            w.fighters[0].ki -= 1.0;
            wait(&mut w, 1);
        }
    }

    #[test]
    fn locking_on_is_an_event_and_can_last() {
        let mut keeps = effect(condition::LOCKED_ON, -1.0);
        (keeps.kind, keeps.times) = (effect_kind::KEEPS_TARGET, 1);
        keeps.frames = Some(30.0);
        let mut w = world(vec![keeps]);
        w.fighters[0].lock_on = None;
        wait(&mut w, 1);
        assert_eq!(tenths(&w), 0);
        let press = |w: &mut BattleWorld| {
            let lock_on = PlayerInput {
                buttons: crate::buttons::LOCK_ON,
                ..Default::default()
            };
            w.step(&[lock_on]);
            wait(w, 1);
            w.fighters[0].lock_on
        };
        assert_eq!(press(&mut w), Some(1));
        assert_eq!(tenths(&w), 1);
        assert_eq!(press(&mut w), Some(1));
        wait(&mut w, 30);
        assert_eq!(tenths(&w), 0);
        assert_eq!(press(&mut w), None);
    }

    #[test]
    fn used_ki_comes_back_by_chance() {
        let mut back = gain(condition::KI_USED, 1.0, effect_kind::KI_BACK, 1.0, 0.0);
        (back.times, back.frames, back.chance) = (-1, None, Some(20));
        let mut w = world(vec![back]);
        w.fighters[0].ki = 300.0;
        let mut lucky = 0;
        for _ in 0..1000 {
            w.fighters[0].use_ki(100.0);
            wait(&mut w, 2);
            lucky += u32::from(w.fighters[0].ki >= 300.0);
            w.fighters[0].ki = 300.0;
        }
        assert!((150..270).contains(&lucky), "{lucky}");
    }

    #[test]
    fn a_soul_can_end_a_guard_break() {
        // Gamma 2's Super Soul, for the first break only.
        let ends = gain(
            condition::GUARD_BROKEN,
            -1.0,
            effect_kind::GUARD_BREAK_TIME,
            -0.99,
            0.001,
        );
        let mut w = world(vec![ends]);
        for expected in [3..=6, 200..=400] {
            let f = &mut w.fighters[0];
            f.stats
                .start_stamina_break(5.0, &mut f.stamina, f.max_stamina);
            let mut ticks = 0;
            while w.fighters[0].stats.is_stamina_broken() {
                wait(&mut w, 1);
                ticks += 1;
            }
            assert!(expected.contains(&ticks), "{ticks}");
            assert_eq!(w.fighters[0].stamina, w.fighters[0].max_stamina);
            wait(&mut w, 1);
        }
    }

    #[test]
    fn a_soul_stays_when_the_fighter_becomes_another_character() {
        let mut w = world(vec![effect(condition::ALWAYS, -1.0)]);
        let f = &mut w.fighters[0];
        let mut base = f.base_stats();
        base.attack.basic_melee *= 2.0;
        f.set_base_stats(base);
        let base = f.base_stats();
        f.apply_bonuses(&base);
        assert!((f.stats.attack_scale.basic_melee - 2.2).abs() < 1e-5);
    }

    #[test]
    fn a_fighter_survives_one_knockout() {
        let mut survives = effect(condition::OWN_KO, -1.0);
        (survives.kind, survives.times) = (effect_kind::SURVIVE, 1);
        let mut after = effect(condition::SURVIVED, -1.0);
        (after.times, after.frames) = (1, Some(600.0));
        after.bonus = StatBonus {
            defence: HitRates {
                basic_melee: -10.0,
                ..HitRates::ZERO
            },
            ..melee(0.1)
        };
        // An amount below 1 leaves 1 health, and no more than there can be.
        for (kind, amount, left) in [
            (effect_kind::SURVIVE, 0.0, 1.0),
            (effect_kind::SURVIVE, 50.0, 50.0),
            (effect_kind::SURVIVE_SHARE, 0.25, 0.25 * 4500.0),
            (effect_kind::SURVIVE_SHARE, 9.0, 4500.0),
        ] {
            let mut survives = survives.clone();
            (survives.kind, survives.amounts[0]) = (kind, amount);
            let mut w = world(vec![survives, after.clone()]);
            (w.fighters[0].health, w.fighters[0].max_health) = (10.0, 4500.0);
            assert!(!w.fighters[0].take_damage(1e6, 0.0, false));
            assert_eq!((w.fighters[0].health, tenths(&w)), (left, 1));
            assert!(!w.fighters[0].stats.ko);
        }

        let mut w = world(vec![survives, after]);
        w.fighters[0].health = 1.0;
        let mut set = BacSet::clone(w.fighters[1].mob_action.bac());
        set.chara_bdm = Some(build_bdm(64, |_, _, raw| {
            let normal = damage_type::NORMAL;
            write_sub(raw, normal, 100, 0, 0.0, 0.0, 0, 0, [0.0; 3], 0.0, 0);
        }));
        w.fighters[1].set_bac(Arc::new(set));
        let hit_first = |w: &mut BattleWorld| {
            w.fighters[1].change_state(crate::MobStateId::Fw);
            wait(w, 1);
            w.fighters[1].enter_skill(20, &Default::default());
            for _ in 0..40 {
                wait(w, 1);
                if let Some(hit) = w.resolved_hits.first() {
                    return hit.clone();
                }
            }
            panic!("no hit");
        };
        assert!(!hit_first(&mut w).ko);
        assert_eq!((w.fighters[0].health, soul(&w).starts().0), (1.0, 1));
        // Nothing hurts for a while.
        let next = hit_first(&mut w);
        assert_eq!((next.damage, next.ko), (0.0, false));
        assert_eq!(w.fighters[0].health, 1.0);
        wait(&mut w, 600);
        assert!(hit_first(&mut w).ko);
        assert!(w.fighters[0].stats.ko);
    }

    /// Knocks a fighter out where it stands.
    fn knock_out(w: &mut BattleWorld, who: usize) {
        let was_ko: Vec<bool> = w.fighters.iter().map(|f| f.stats.ko).collect();
        w.fighters[who].take_damage(1e9, 0.0, false);
        w.fighters[who].change_state(crate::MobStateId::Down);
        w.resolved_hits.clear();
        w.tell_super_souls(&was_ko);
    }

    /// Ticks until a fighter that is out has got up.
    fn until_revived(w: &mut BattleWorld, who: usize) -> Option<u32> {
        (1..2000).find(|_| {
            wait(w, 1);
            !w.fighters[who].stats.ko
        })
    }

    #[test]
    fn a_full_gauge_revives() {
        use crate::MobStateId::*;
        let mut once_up = effect(condition::REVIVED, -1.0);
        once_up.times = 1;
        let mut better = effect(condition::OWN_KO, -1.0);
        better.bonus = StatBonus {
            revive_health: 0.15,
            ..StatBonus::ZERO
        };
        let mut w = world(vec![once_up, better]);
        let most = w.fighters[0].max_health;
        for _ in 0..2 {
            let before = tenths(&w);
            knock_out(&mut w, 0);
            wait(&mut w, 300);
            // It stays down, and what waits for a revival waits.
            assert!(w.fighters[0].stats.ko);
            assert_eq!((w.fighters[0].state.id, tenths(&w)), (Dead, before));
            w.fighters[0].stats.revival = 1e9;
            assert!(until_revived(&mut w, 0).is_some_and(|ticks| ticks < 200));
            let f = &w.fighters[0];
            assert!((f.health / most - 0.345).abs() < 1e-4, "{}", f.health);
            assert_eq!((f.ki, f.stats.revival), (0.0, 0.0));
            assert_eq!(f.stamina, f.max_stamina);
            assert_eq!((f.state.id, f.is_invincible()), (Recovery, true));
            assert_eq!(tenths(&w), 1, "once, and it stays");
            wait(&mut w, 600);
            assert!(w.fighters[0].state.id.is_idle());
            assert!(!w.fighters[0].is_invincible());
        }
    }

    #[test]
    fn a_soul_can_fill_its_own_gauge() {
        let mut fills = effect(condition::KNOCKED_OUT, -1.0);
        fills.kind = effect_kind::REVIVES_ITSELF;
        fills.amounts[0] = 0.4;
        fills.frames = Some(22.0 * 60.0);
        fills.bonus = StatBonus {
            revive_health: -0.3,
            ..StatBonus::ZERO
        };
        for times in [-1, 1] {
            fills.times = times;
            let mut w = world(vec![fills.clone()]);
            for ko in 1..=2 {
                let starts = soul(&w).starts().0;
                knock_out(&mut w, 0);
                let ticks = until_revived(&mut w, 0);
                if times == 1 && ko == 2 {
                    assert_eq!(ticks, None);
                    break;
                }
                // 1440 at 0.4 times 3 for each frame, and the getting up.
                assert!(
                    ticks.is_some_and(|t| (1200..1400).contains(&t)),
                    "{ticks:?}"
                );
                assert_eq!(soul(&w).starts().0, starts + 1);
                let f = &w.fighters[0];
                assert!((f.health / f.max_health - 0.21).abs() < 1e-4);
                wait(&mut w, 1400);
                assert_eq!(soul(&w).icon(), None);
            }
        }
    }

    #[test]
    fn souls_hear_of_revived_enemies() {
        let mut w = world(vec![effect(condition::ENEMY_REVIVED, -1.0)]);
        knock_out(&mut w, 1);
        wait(&mut w, 100);
        assert_eq!(tenths(&w), 0);
        w.fighters[1].stats.revival = 1e9;
        assert!(until_revived(&mut w, 1).is_some());
        assert_eq!(tenths(&w), 1);
        // One that is out itself does not.
        let mut w = world(vec![effect(condition::ENEMY_REVIVED, -1.0)]);
        knock_out(&mut w, 0);
        knock_out(&mut w, 1);
        w.fighters[1].stats.revival = 1e9;
        assert!(until_revived(&mut w, 1).is_some());
        assert_eq!(tenths(&w), 0);
    }

    /// The trait of a Namekian, whose numbers are the game's, beside a soul
    /// with the effects.
    fn namekian(own: Vec<SoulEffect>) -> BattleWorld {
        let mut w = world(vec![]);
        let heals = SoulEffect {
            kind: effect_kind::HEALTH_SHARE,
            amounts: [0.0001, 0.0, 0.0, 0.0, 0.0, 0.0],
            start_vfx: None,
            lasting_vfx: Some((1, 263)),
            bonus: StatBonus::ZERO,
            ..effect(condition::HEALTH_BELOW, 25.0)
        };
        assert!(supports(&heals));
        let item = |id, effects| SuperSoul {
            id,
            name: "Go!".to_owned(),
            effects,
        };
        let own = (!own.is_empty()).then(|| Arc::new(item(102, own)));
        w.fighters[0].set_souls(own, Some(&item(232, vec![heals])));
        w
    }

    #[test]
    fn a_race_heals_at_low_health_without_a_super_soul() {
        let mut w = namekian(vec![]);
        let most = w.fighters[0].max_health;
        w.fighters[0].health = most * 0.5;
        wait(&mut w, 60);
        assert_eq!(w.fighters[0].health, most * 0.5);

        w.fighters[0].health = most * 0.2;
        wait(&mut w, 110);
        let share = w.fighters[0].health / most;
        assert!((0.21..0.2111).contains(&share), "{share}");
        assert_eq!(soul(&w).lasting_vfx(), [None, Some((1, 263))]);
        assert_eq!(soul(&w).shown_name(), None);
        assert_eq!(soul(&w).icon(), None);

        // Only up to a quarter.
        wait(&mut w, 600);
        let share = w.fighters[0].health / most;
        assert!((0.25..0.2502).contains(&share), "{share}");
        assert_eq!(soul(&w).lasting_vfx(), [None; 2]);
    }

    #[test]
    fn the_trait_of_a_race_works_beside_a_super_soul() {
        let mut w = namekian(vec![effect(condition::HEALTH_BELOW, 25.0)]);
        w.fighters[0].health = w.fighters[0].max_health * 0.2;
        let before = w.fighters[0].health;
        wait(&mut w, 60);
        assert!(w.fighters[0].health > before);
        assert_eq!(soul(&w).bonus(), melee(0.1));
        assert_eq!(soul(&w).lasting_vfx(), [Some((0, 71)), Some((1, 263))]);
        assert!(soul(&w).shown_name().is_some());
        assert!(soul(&w).icon().is_some());
    }

    #[test]
    fn hits_that_do_damage_are_an_event() {
        let mut w = blow_world(vec![SoulEffect {
            times: -1,
            ..gain(condition::DID_DAMAGE, 0.1, effect_kind::STAMINA, 0.25, 0.25)
        }]);
        w.fighters[0].did_damage(0.0);
        assert_eq!(soul(&w).starts().0, 0);
        strike(&mut w, 460);
        assert!(w.fighters[1].health < w.fighters[1].max_health);
        assert_eq!(soul(&w).starts().0, 1);
    }

    #[test]
    fn ki_can_come_by_itself_from_the_start() {
        let mut w = world(vec![SoulEffect {
            frames: None,
            times: -1,
            lasting_vfx: None,
            ..gain(condition::FROM_START, -1.0, effect_kind::KI, 0.5, 1.0)
        }]);
        w.fighters[0].ki = 100.0;
        wait(&mut w, 10);
        assert!((w.fighters[0].ki - 105.0).abs() < 1e-3);
        assert_eq!(soul(&w).icon(), None);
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
