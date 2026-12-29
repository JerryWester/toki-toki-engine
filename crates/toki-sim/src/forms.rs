//! Transformations: what an awoken skill turns a fighter into, until it ends
//! it, runs out of what the form lives on, or the battle is over.
//!
//! `Mob::StartForm` (0x1400ca320), `Mob::RevertForm` (0x1400c9a20) and what
//! ends a form by itself (0x1400eaa10) in the decomp's `Mob.cpp`. The kinds are
//! the numbers of `Mob +0x22ec`: a skill names that of its first stage and the
//! later stages follow it.
//!
//! Left out: what only created characters or quests have (the colours of the
//! hair, the skills of a form, the timer of Beast's kind).

use toki_formats::bcm::BcmEntry;
use toki_formats::chara_stats::{CharaStats, FormRates};
use toki_formats::power_up::StatBonus;

use crate::buffs::{ItemEffects, hash_stats};
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::mob_action::SkillInfo;
use crate::mob_state::MobStateId;

/// Skill slot of the awoken skill.
const AWOKEN_SLOT: i32 = 8;

/// Kinds of transformations that have rules of their own.
mod kind {
    /// The one kind whose user gets ki as if it were not transformed.
    pub const KEEPS_KI_GAIN: i16 = 0x0a;
    /// Ends with any reaction to a hit.
    pub const ENDS_WHEN_HIT: i16 = 0x0b;
    pub const GIANT: i16 = 0x0c;
    pub const LIVES_ON_STAMINA_UNBROKEN: i16 = 0x0e;
}

/// The transformation that a fighter is in.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// `Mob +0x22ec`.
    kind: i16,
    /// Which stage of the skill it is, from 0.
    stage: i16,
    /// The part set of the character's file that it wears instead of its
    /// costume.
    part_set: Option<u32>,
    /// The fighter's stats without any changes.
    pub(crate) base: CharaStats,
    bonus: StatBonus,
    pub(crate) items: ItemEffects,
}

impl Form {
    pub fn kind(&self) -> i16 {
        self.kind
    }

    pub fn stage(&self) -> i16 {
        self.stage
    }

    pub fn part_set(&self) -> Option<u32> {
        self.part_set
    }

    pub(crate) fn bonus(&self) -> StatBonus {
        self.bonus.plus(self.items.bonus())
    }

    /// The share actions it idles with on the ground and in the air.
    pub(crate) fn idles(&self) -> Option<[i32; 2]> {
        match self.kind {
            0x17 => Some([0x1c2, 0x1c3]),
            0x1c => Some([0xd3, 0xd4]),
            // Kind 1 does it for one character only (`GHM`).
            0x02 | 0x03 | 0x0d | 0x16 => Some([0xe0, 0xe1]),
            _ => None,
        }
    }

    /// `Mob::Func0EA5A0`: stamina does not come back in these, and they end
    /// when it is gone.
    fn lives_on_stamina(&self) -> bool {
        matches!(
            self.kind,
            0x04..=0x06 | kind::GIANT | kind::LIVES_ON_STAMINA_UNBROKEN | 0x14 | 0x15 | 0x1b
        )
    }

    /// Those that live on ki end without it.
    fn lives_on_ki(&self) -> bool {
        matches!(self.kind, 0x18 | 0x19)
    }

    fn ends_in_stamina_break(&self) -> bool {
        matches!(
            self.kind,
            kind::ENDS_WHEN_HIT | kind::GIANT | kind::LIVES_ON_STAMINA_UNBROKEN | 0x1e
        )
    }

    fn ends_when_hit(&self) -> bool {
        matches!(self.kind, kind::ENDS_WHEN_HIT | kind::GIANT)
    }
}

/// What a command asks about transformations (`Mob::vf57`, condition 0x100).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FormContext {
    /// The form that the fighter is in.
    pub kind: Option<i16>,
    /// The stage that the entry starts, and the stages of its skill: the first
    /// kind and their number.
    pub stage: i16,
    pub stages: Option<(i16, i16)>,
    /// The only form that the entry works in, or -1.
    pub only: i16,
}

impl FormContext {
    pub fn new(form: Option<&Form>, entry: &BcmEntry, skill: Option<&SkillInfo>) -> Self {
        let stages = skill.and_then(|s| s.transformation);
        Self {
            kind: form.map(Form::kind),
            stage: entry.form_stage,
            stages: stages.map(|t| (t.first_kind, t.stages)),
            only: entry.form,
        }
    }

    /// Whether a transformed fighter may use the entry. A stage that the
    /// fighter has reached or passed cannot start again.
    pub fn allows_next(&self) -> bool {
        let Some(now) = self.kind else { return false };
        if self.stage > 0 {
            let (first, count) = self.stages.unwrap_or_default();
            // As in the game, which compares with the outcome of a comparison
            // here.
            let later = i16::from(first < now);
            let next = match self.stages {
                Some(_) => first + self.stage,
                None => 0,
            };
            if next <= now && later <= now && now < first + count {
                return false;
            }
        }
        self.only <= -1 || self.only == now
    }
}

impl Fighter {
    /// What it has transformed into.
    pub fn form(&self) -> Option<&Form> {
        self.form.as_deref()
    }

    /// The rates that only count while transformed.
    pub(crate) fn form_rates(&self) -> FormRates {
        match self.form {
            Some(_) => self.stats.form,
            None => FormRates::ONE,
        }
    }

    /// `MobStatsB0::GetKiGain`.
    pub(crate) fn ki_gain_rate(&self) -> f32 {
        let keeps = self.form().is_some_and(|f| f.kind == kind::KEEPS_KI_GAIN);
        let rate = if keeps {
            1.0
        } else {
            self.form_rates().ki_gain
        };
        self.stats.ki_gain_rate * rate
    }

    /// `Mob::SetActionRate` (0x1400d70a0).
    pub(crate) fn set_action_rate(&mut self, rate: f32) {
        let own = match self.state.id {
            MobStateId::LockSkill | MobStateId::LockSkillDamage | MobStateId::Dead => 1.0,
            _ => self.form_rates().action_speed,
        };
        self.mob_action.set_anim_speed(rate * own);
    }

    pub(crate) fn form_stops_recovery(&self) -> bool {
        self.form().is_some_and(Form::lives_on_stamina)
    }

    /// Function 0x0d of an action: the transformation of the skill that plays,
    /// in the stage that its command asked for.
    pub(crate) fn transform(&mut self) {
        let slot = usize::try_from(self.mob_action.active_skill_slot());
        let info = slot.map(|i| self.mob_action.bac().skill_info.get(i));
        let Ok(Some(Some(skill))) = info else { return };
        let Some(transformation) = skill.transformation else {
            return;
        };
        let command = self.command.buffered_result().resolved;
        let stage = command.map_or(0, |entry| entry.form_stage.max(0));
        self.start_form(
            transformation.first_kind + stage,
            stage,
            transformation.part_set(stage),
            transformation.power_up_of(stage),
        );
    }

    /// `Mob::StartForm` (0x1400ca320). A new stage takes the place of the last.
    fn start_form(&mut self, kind: i16, stage: i16, part_set: Option<u32>, power_up: i32) {
        let base = self.base_stats();
        let mut form = Form {
            kind,
            stage,
            part_set,
            base,
            bonus: StatBonus::ZERO,
            items: ItemEffects::new(),
        };
        let all = self.mob_action.bac().power_ups.clone();
        if let Some(power_up) = all.as_ref().and_then(|all| all.get(power_up)) {
            form.bonus = power_up.bonus;
            form.items.add(power_up);
        }
        self.form = Some(Box::new(form));
        self.apply_bonuses(&base);
        self.set_action_rate(1.0);
    }

    /// `Mob::RevertForm` (0x1400c9a20).
    pub(crate) fn revert_form(&mut self) {
        let Some(form) = self.form.take() else { return };
        self.apply_bonuses(&form.base);
        self.set_action_rate(1.0);
        let action = self.mob_action.action_id() - self.mob_action.bac().share_base;
        if matches!(self.state.id, MobStateId::Fw | MobStateId::ShootingFw)
            && form.idles().is_some_and(|ids| ids.contains(&action))
        {
            self.change_state(self.state.id);
        }
    }

    /// Ends the transformation when it has run out of what it lives on
    /// (`Mob::Func0EAA10`, 0x1400eaa10).
    pub(crate) fn tick_form(&mut self) {
        let Some(form) = self.form.as_deref() else {
            return;
        };
        // Not in the middle of the skill itself.
        if self.mob_action.active_skill_slot() == AWOKEN_SLOT {
            return;
        }
        let state = self.state.id;
        let is_held = matches!(state, MobStateId::LockSkill | MobStateId::LockSkillDamage);
        if is_held && matches!(form.kind, kind::GIANT | kind::LIVES_ON_STAMINA_UNBROKEN) {
            return;
        }
        let broken = self.stats.is_stamina_broken();
        let exhausted = form.lives_on_stamina() && self.stamina <= 0.0;
        let ends = exhausted
            || (form.lives_on_ki() && self.ki <= 0.0)
            || (form.ends_in_stamina_break() && broken)
            || (form.ends_when_hit() && state.is_damage_state());
        if !ends {
            return;
        }
        if exhausted && !broken {
            if state.is_damage_state() || is_held || state == MobStateId::JustGuardDamage {
                self.stats
                    .start_stamina_break(-1.0, &mut self.stamina, self.max_stamina);
            } else if state != MobStateId::Dead {
                self.change_state(MobStateId::GuardBreak);
            }
        }
        self.revert_form();
    }
}

impl Checksum for Form {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            kind,
            stage,
            part_set,
            base,
            bonus,
            items,
        } = self;
        kind.checksum(h);
        stage.checksum(h);
        part_set.checksum(h);
        hash_stats(base, h);
        hash_stats(bonus, h);
        items.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bac::{BacFunction, BacItemHeader, BacTypeItems};
    use toki_formats::chara_stats::HitRates;
    use toki_formats::power_up::{ALWAYS, ItemEffect, PowerUp, PowerUpItem, PowerUps, effect_kind};
    use toki_formats::skill::Transformation;

    use super::*;
    use crate::damage::tests::{build_bdm, combat_world};
    use crate::fighter::stamina_cost;
    use crate::mob_action::{BacSet, slot};
    use crate::scenario::demo_bac;
    use crate::{BattleWorld, PlayerInput, Simulation};

    /// The power-up of the first stage; the second one's is the next.
    const STAGE_1: i32 = 100;
    const BUFF: i32 = 12;
    const RATES: FormRates = FormRates {
        action_speed: 1.5,
        ki_gain: 0.5,
        stamina_attack: 2.0,
        damage_taken: 1.25,
    };

    fn attack(share: f32) -> StatBonus {
        StatBonus {
            attack: HitRates {
                basic_melee: share,
                ..HitRates::ZERO
            },
            ..StatBonus::ZERO
        }
    }

    /// The first fighter has a transformation of two stages from `kind` on.
    fn world(kind: i16) -> BattleWorld {
        let row = |id, share, frames| PowerUp {
            id,
            vfx: None,
            items: [None, None],
            bonus: attack(share),
            frames,
        };
        let mut w = combat_world(build_bdm(64, |_, _, _| {}), |_| {});
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        set.power_ups = Some(Arc::new(PowerUps {
            rows: vec![
                row(STAGE_1, 0.1, 0.0),
                row(STAGE_1 + 1, 0.2, 0.0),
                row(BUFF, 0.5, 30.0),
            ],
        }));
        let mut bac = demo_bac();
        bac.entries[0]
            .types
            .push(BacTypeItems::Function(vec![BacFunction {
                hdr: BacItemHeader {
                    start_time: 3,
                    duration: 1,
                    unk04: 0,
                    cond_flags: 0,
                },
                func_type: 0x0d,
                unk0a: 0,
                params: [0.0; 5],
            }]));
        set.slots[slot::SKILL0 + AWOKEN_SLOT as usize] = Some(bac);
        set.skill_info[AWOKEN_SLOT as usize] = Some(SkillInfo {
            transformation: Some(Transformation::new(kind, 2, STAGE_1 as i16, 40)),
            ..Default::default()
        });
        w.fighters[0].set_bac(Arc::new(set));
        w.fighters[0].stats.form = RATES;
        w
    }

    fn enter(w: &mut BattleWorld, kind: i16, stage: i16) {
        let power_up = STAGE_1 + i32::from(stage);
        w.fighters[0].start_form(kind + stage, stage, Some(40), power_up);
    }

    fn wait(w: &mut BattleWorld, ticks: u32) {
        for _ in 0..ticks {
            w.step(&[PlayerInput::default(); 2]);
        }
    }

    fn power(w: &BattleWorld) -> f32 {
        w.fighters[0].stats.attack_scale.basic_melee
    }

    #[test]
    fn the_action_of_the_skill_transforms() {
        let mut w = world(0);
        let first = w.fighters[0].mob_action.bac().base_ids[slot::SKILL0 + AWOKEN_SLOT as usize];
        w.fighters[0].enter_skill(first, &Default::default());
        assert_eq!(w.fighters[0].form(), None);
        wait(&mut w, 6);
        let form = w.fighters[0].form().unwrap();
        assert_eq!((form.kind(), form.part_set()), (0, Some(40)));
        assert!((power(&w) - 1.1).abs() < 1e-6);
    }

    #[test]
    fn stages_replace_each_other_and_buffs_add_up() {
        let mut w = world(0);
        enter(&mut w, 0, 0);
        w.fighters[0].start_power_up(BUFF);
        assert!((power(&w) - 1.6).abs() < 1e-6);
        enter(&mut w, 0, 1);
        assert!((power(&w) - 1.7).abs() < 1e-6);
        // The buff runs out, the form stays.
        wait(&mut w, 30);
        assert_eq!(w.fighters[0].buffs(), None);
        assert!((power(&w) - 1.2).abs() < 1e-6);
        // The other way round.
        w.fighters[0].start_power_up(BUFF);
        w.fighters[0].revert_form();
        assert!((power(&w) - 1.5).abs() < 1e-6);
        wait(&mut w, 30);
        assert_eq!(power(&w), 1.0);
    }

    #[test]
    fn the_costumes_rates_count_only_while_transformed() {
        let mut w = world(0);
        let gain = w.fighters[0].ki_gain_rate();
        enter(&mut w, 0, 0);
        let f = &w.fighters[0];
        assert_eq!(f.form_rates(), RATES);
        assert_eq!(f.ki_gain_rate(), gain * 0.5);
        assert_eq!(f.mob_action.anim_speed(), 1.5);
        w.fighters[0].revert_form();
        let f = &w.fighters[0];
        assert_eq!(f.form_rates(), FormRates::ONE);
        assert_eq!(f.ki_gain_rate(), gain);
        assert_eq!(f.mob_action.anim_speed(), 1.0);
    }

    #[test]
    fn some_forms_live_on_stamina_and_break_without_it() {
        const KAIOKEN: i16 = 4;
        let mut w = world(KAIOKEN);
        w.fighters[0].stamina = 50.0;
        enter(&mut w, KAIOKEN, 0);
        wait(&mut w, 30);
        assert_eq!(w.fighters[0].stamina, 50.0);
        w.fighters[0].stamina = 0.0;
        wait(&mut w, 1);
        assert_eq!(w.fighters[0].form(), None);
        assert!(w.fighters[0].stats.is_stamina_broken());

        // A Super Saiyan's stays, and its stamina comes back.
        let mut w = world(0);
        w.fighters[0].stamina = 0.0;
        enter(&mut w, 0, 0);
        wait(&mut w, 30);
        assert!(w.fighters[0].form().is_some());
        assert!(w.fighters[0].stamina > 0.0);
    }

    /// An item with one effect.
    fn item(kind: i32, condition: i32, times: i32, amount: f32) -> Option<PowerUpItem> {
        let bonus = StatBonus::ZERO;
        let effect = ItemEffect {
            kind,
            condition,
            times,
            amount,
            bonus,
        };
        Some(PowerUpItem {
            id: 203,
            effects: [Some(effect), None, None],
        })
    }

    /// Enters a form whose power-up has `items`.
    fn enter_with(w: &mut BattleWorld, items: [Option<PowerUpItem>; 2]) {
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        let mut all = PowerUps::clone(set.power_ups.as_ref().unwrap());
        all.rows[0].items = items;
        set.power_ups = Some(Arc::new(all));
        w.fighters[0].mob_action.set_bac(Arc::new(set));
        enter(w, 0, 0);
    }

    #[test]
    fn items_drain_until_the_form_ends_and_never_ko() {
        let mut w = world(0);
        let drain = item(effect_kind::HEALTH, ALWAYS, -1, -0.5);
        let once = item(effect_kind::KI, ALWAYS, 1, 20.0);
        let once = once.map(|i| PowerUpItem { id: 204, ..i });
        enter_with(&mut w, [drain, once]);
        w.fighters[0].health = 100.0;
        w.fighters[0].ki = 0.0;
        wait(&mut w, 10);
        assert_eq!((w.fighters[0].health, w.fighters[0].ki), (95.0, 20.0));
        w.fighters[0].health = 2.0;
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, 1.0);
        w.fighters[0].health = 50.0;
        w.fighters[0].revert_form();
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, 50.0);

        // One that waits for something else does nothing.
        enter_with(&mut w, [item(effect_kind::HEALTH, 138, -1, -0.5), None]);
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, 50.0);
    }

    #[test]
    fn commands_cost_less_stamina_except_evasive_skills() {
        let mut w = world(0);
        enter_with(
            &mut w,
            [item(effect_kind::STAMINA_COST, ALWAYS, -1, 0.5), None],
        );
        let rate = w.fighters[0].stamina_cost_rate();
        let mut entry = crate::scenario::demo_bcm().entries[1];
        entry.stamina_cost = 100;
        assert_eq!(stamina_cost(&entry, rate), 50.0);
        entry.button_mask = toki_formats::bcm::button_bits::EVASIVE;
        assert_eq!(stamina_cost(&entry, rate), 100.0);
        w.fighters[0].revert_form();
        assert_eq!(w.fighters[0].stamina_cost_rate(), 1.0);
    }

    #[test]
    fn commands_ask_for_a_form_or_none() {
        let ctx = |kind, stage, only| FormContext {
            kind,
            stage,
            stages: Some((20, 3)),
            only,
        };
        assert!(!ctx(None, 0, -1).allows_next());
        assert!(ctx(Some(20), 0, -1).allows_next());
        // From the first stage to the second, but not to the one it is in.
        assert!(ctx(Some(20), 1, -1).allows_next());
        assert!(!ctx(Some(21), 1, -1).allows_next());
        assert!(!ctx(Some(22), 1, -1).allows_next());
        assert!(ctx(Some(21), 2, -1).allows_next());
        assert!(ctx(Some(22), 0, 22).allows_next());
        assert!(!ctx(Some(21), 0, 22).allows_next());
    }

    #[test]
    fn forms_are_hashed_and_plain_fighters_are_as_before() {
        let mut w = world(0);
        let plain = Simulation::checksum(&w);
        enter(&mut w, 0, 0);
        let first = Simulation::checksum(&w);
        enter(&mut w, 0, 1);
        assert_ne!(first, plain);
        assert_ne!(first, Simulation::checksum(&w));
    }
}
