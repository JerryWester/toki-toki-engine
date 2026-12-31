//! Transformations: what an awoken skill turns a fighter into, until it ends
//! it, runs out of what the form lives on, or the battle is over.
//!
//! `Mob::StartForm` (0x1400ca320), `Mob::RevertForm` (0x1400c9a20) and what
//! ends a form by itself (0x1400eaa10) in the decomp's `Mob.cpp`. The kinds are
//! the numbers of `Mob +0x22ec`: a skill names that of its first stage and the
//! later stages follow it.
//!
//! The game also has four rates that count while transformed: the speed of the
//! actions, the ki and stamina of hits and the damage taken (`MobStatsB0 +0x38`
//! to `+0x44`). Nothing was found in `DBXV2.exe` that makes them differ from 1,
//! so they are not here.
//!
//! Some forms turn the fighter into another character with its own body, moves,
//! stats and skills ([`FormChara`]): "Super Saiyan" of Broly (Restrained) and
//! of Broly (DB Super), and "Purification" of created Majins.
//!
//! Left out: what only quests have (the timer of Beast's kind). The colours of a created character's hair are drawn, and do not count
//! here.

use std::sync::Arc;

use toki_formats::bcm::BcmEntry;
use toki_formats::body_shape::BodyShape;
use toki_formats::chara_stats::CharaStats;
use toki_formats::power_up::StatBonus;
use toki_formats::super_soul::condition;

use crate::buffs::{ItemEffects, hash_stats};
use crate::checksum::{Checksum, StateHasher};
use crate::command::BcmSet;
use crate::default_camera::CameraParams;
use crate::fighter::Fighter;
use crate::mob_action::{BacSet, SkillInfo};
use crate::mob_state::MobStateId;
use crate::stage_mesh::Body;

/// Skill slot of the awoken skill.
const AWOKEN_SLOT: i32 = 8;

/// Kinds of transformations that have rules of their own.
pub mod kind {
    /// Power Pole Pro, on which the user stands: ends with any reaction to a
    /// hit.
    pub const ON_POLE: i16 = 0x0b;
    pub const GIANT: i16 = 0x0c;
    pub const LIVES_ON_STAMINA_UNBROKEN: i16 = 0x0e;
    /// "The Power to Overcome": the first stage, to which the second goes back
    /// after a while, and a third that no created character reaches.
    pub const OVERCOME: i16 = 0x27;
    pub const OVERCOME_TIMED: i16 = 0x28;
    pub const OVERCOME_LAST: i16 = 0x29;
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
    /// For [`kind::OVERCOME_TIMED`]: until it goes back to the first stage.
    frames_left: Option<f32>,
    /// The fighter's own commands and actions, if the form has others.
    own_moves: Option<OwnMoves>,
    /// The stage whose [`FormChara`] it is, and what it was before.
    chara: Option<(i16, OwnBody)>,
}

/// Another character that a stage of an awoken skill turns a fighter into.
#[derive(Debug, Clone)]
pub struct FormChara {
    pub bcm: Arc<BcmSet>,
    pub bac: Arc<BacSet>,
    /// Without any it keeps those of the fighter.
    pub stats: Option<CharaStats>,
    pub body: Body,
    pub shape: BodyShape,
    /// See the same fields of [`Fighter`].
    pub view_height: f32,
    pub center_height: f32,
    pub reach: f32,
    pub size_class: usize,
    pub build: u8,
    /// How the camera frames it.
    pub camera: Option<CameraParams>,
}

/// What a fighter goes back to after it was another character.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OwnBody {
    base: CharaStats,
    body: Body,
    shape: BodyShape,
    view_height: f32,
    center_height: f32,
    reach: f32,
    size_class: usize,
    build: u8,
}

/// What a fighter goes back to at the end of a form with moves of its own.
#[derive(Debug, Clone, Default)]
struct OwnMoves {
    bcm: Option<Arc<BcmSet>>,
    bac: Option<Arc<BacSet>>,
}

/// They are files, which never change.
impl PartialEq for OwnMoves {
    fn eq(&self, other: &Self) -> bool {
        self.bcm.is_some() == other.bcm.is_some() && self.bac.is_some() == other.bac.is_some()
    }
}

impl Form {
    pub fn kind(&self) -> i16 {
        self.kind
    }

    /// `Mob::TryClash`: blows of these forms never clash.
    pub(crate) fn may_clash(&self) -> bool {
        !matches!(self.kind, kind::ON_POLE | kind::GIANT)
    }

    pub fn stage(&self) -> i16 {
        self.stage
    }

    /// Frames of 1/60 second until this stage ends by itself, if it does.
    pub fn frames_left(&self) -> Option<f32> {
        self.frames_left
    }

    pub fn part_set(&self) -> Option<u32> {
        self.part_set
    }

    /// The stage whose character ([`Fighter::form_charas`]) the fighter is.
    pub fn chara(&self) -> Option<i16> {
        self.chara.map(|(stage, _)| stage)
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

    /// `MobAction::vf21`, function 0x16 (0x1400fd80e): actions give no stamina
    /// in Kaioken. Unlike in [`Form::lives_on_stamina`], they do in the other
    /// forms, such as Super Saiyan Blue Kaioken.
    fn is_kaioken(&self) -> bool {
        matches!(self.kind, 0x04..=0x06)
    }

    /// Those that live on ki end without it.
    fn lives_on_ki(&self) -> bool {
        matches!(self.kind, 0x18 | 0x19)
    }

    fn ends_in_stamina_break(&self) -> bool {
        matches!(
            self.kind,
            kind::ON_POLE | kind::GIANT | kind::LIVES_ON_STAMINA_UNBROKEN | 0x1e
        )
    }

    fn ends_when_hit(&self) -> bool {
        matches!(self.kind, kind::ON_POLE | kind::GIANT)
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

    /// The other character that it is while transformed, if it is one.
    pub fn form_chara(&self) -> Option<&FormChara> {
        let stage = self.form()?.chara()?;
        self.form_chara_of(stage)
    }

    fn form_chara_of(&self, stage: i16) -> Option<&FormChara> {
        let mut all = self.form_charas.iter();
        all.find(|(s, _)| *s == stage).map(|(_, chara)| chara)
    }

    /// Stands on the Power Pole, and so never on the ground
    /// (`Mob::CheckGroundContact`, `Mob::UpdateGrounded`).
    pub(crate) fn is_on_pole(&self) -> bool {
        self.form().is_some_and(|form| form.kind == kind::ON_POLE)
    }

    pub(crate) fn form_stops_recovery(&self) -> bool {
        self.form().is_some_and(Form::lives_on_stamina)
    }

    /// Function 0x16 of an action with a negative amount gives stamina. What
    /// buffs and Super Souls give does not come through here, and works in
    /// Kaioken too (0x140062be0).
    pub(crate) fn gain_stamina_from_action(&mut self, amount: f32) {
        let is_kaioken = self.form().is_some_and(Form::is_kaioken);
        if !is_kaioken && self.stats.stamina_regen_move > 0.0 {
            self.stamina = (self.stamina + amount).min(self.max_stamina);
        }
    }

    /// Function 0x0d of an action: the transformation of the skill that plays,
    /// in the stage that its command asked for. Only some kinds end after
    /// these seconds.
    pub(crate) fn transform(&mut self, seconds: f32) {
        let command = self.command.buffered_result().resolved;
        let stage = command.map_or(0, |entry| entry.form_stage.max(0));
        self.start_stage(self.mob_action.active_skill_slot(), stage, seconds);
    }

    fn start_stage(&mut self, slot: i32, stage: i16, seconds: f32) {
        let slot = usize::try_from(slot);
        let info = slot.map(|i| self.mob_action.bac().skill_info.get(i));
        let Ok(Some(Some(skill))) = info else { return };
        let Some(transformation) = skill.transformation else {
            return;
        };
        let number = skill.number;
        let (part_set, power_up) = (
            transformation.part_set(stage),
            transformation.power_up_of(stage),
        );
        let kind = transformation.first_kind + stage;
        // Each stage of these counts as a transformation of its own for the
        // Super Souls that work while transformed (0x140068f70).
        if self.form.is_some() && matches!(kind, kind::OVERCOME..=kind::OVERCOME_LAST) {
            self.end_awoken_souls();
        }
        self.soul_event(condition::AWOKEN, Some(number));
        self.start_form(kind, stage, part_set, power_up);
        if kind == kind::OVERCOME_TIMED
            && let Some(form) = &mut self.form
        {
            form.frames_left = Some(seconds * 60.0);
        }
    }

    /// `Mob::StartForm` (0x1400ca320). A new stage takes the place of the last.
    pub(crate) fn start_form(
        &mut self,
        kind: i16,
        stage: i16,
        part_set: Option<u32>,
        power_up: i32,
    ) {
        let before = self.form.as_mut();
        let (own_moves, own_body) = before.map_or((None, None), |f| (f.own_moves.take(), f.chara));
        let (own_moves, chara) = if let Some(chara) = self.form_chara_of(stage).cloned() {
            let own_moves = own_moves.unwrap_or_else(|| OwnMoves {
                bcm: Some(Arc::clone(self.command.bcm())),
                bac: Some(Arc::clone(self.mob_action.bac())),
            });
            let own_body = own_body.map_or_else(|| self.own_body(), |(_, own)| own);
            self.become_chara(&chara, &own_body);
            (Some(own_moves), Some((stage, own_body)))
        } else if own_moves.is_none() && stage == 0 {
            (self.take_form_moves(), None)
        } else {
            (own_moves, own_body)
        };
        let base = self.base_stats();
        let mut form = Form {
            kind,
            stage,
            part_set,
            base,
            bonus: StatBonus::ZERO,
            items: ItemEffects::new(),
            frames_left: None,
            own_moves,
            chara,
        };
        let all = self.mob_action.bac().power_ups.clone();
        if let Some(power_up) = all.as_ref().and_then(|all| all.get(power_up)) {
            form.bonus = power_up.bonus;
            form.items.add(power_up);
        }
        self.form = Some(Box::new(form));
        self.apply_bonuses(&base);
    }

    /// What the skill palette calls the awoken skill: the stage that using it
    /// now would lead to, or the end of the transformation.
    pub fn awoken_skill_name(&self) -> Option<&str> {
        let skill = self.mob_action.bac().skill_info[AWOKEN_SLOT as usize].as_ref()?;
        let name = skill
            .awoken_names
            .as_ref()
            .and_then(|names| match self.offered_stage(skill) {
                Some(stage) => names.stages.get(stage as usize)?.as_deref(),
                None => names.release.as_deref(),
            });
        Some(name.unwrap_or(&skill.name))
    }

    /// The stage whose name the palette shows, `None` for the way back. Part of
    /// `MainSystem`'s frame in the decomp's `Core/MainSystem.cpp`. The game
    /// doesn't look at the skill's commands here: the ki that each stage takes
    /// is in the code.
    fn offered_stage(&self, skill: &SkillInfo) -> Option<i16> {
        const NEVER: f32 = f32::INFINITY;
        // -1 while not transformed.
        let current = self.form.as_ref().map_or(-1, |f| f.stage);
        let stages = skill.transformation.as_ref()?.stages;
        // Some go up one stage at a time, however much ki there is.
        let (costs, is_stepwise) = match skill.number {
            // Kaioken.
            5 => ([100.0, 300.0, 500.0], false),
            // Super Saiyan of GT, which leaves out the second stage.
            40 => ([100.0, NEVER, 500.0], false),
            // Super Saiyan Blue Kaioken and Ultra Instinct.
            800 | 1350 => ([500.0, 500.0, 500.0], true),
            // Broly (DB Super) goes straight to the last stage.
            2260 if current >= 0 => return None,
            // These have their own order.
            2320 | 2321 => {
                return match current {
                    -1 => Some(0),
                    0 | 1 => Some(1),
                    2 => Some(2),
                    _ => None,
                };
            }
            _ => ([300.0, 400.0, 500.0], false),
        };
        if current + 1 >= stages {
            return None;
        }
        let stage = (0..stages.min(costs.len() as i16))
            .filter(|&stage| self.ki >= costs[stage as usize])
            .filter(|&stage| !is_stepwise || stage <= current + 1)
            .max();
        // Someone who is not transformed always sees a stage.
        let stage = stage.or((current < 0).then_some(0))?;
        (stage > current).then_some(stage)
    }

    /// Some skills replace the character's own commands and actions: Dyspo's
    /// "Supersonic Mode" has faster attacks and other combos. The game loads
    /// them for the first stage only (0x1400e7a00).
    fn take_form_moves(&mut self) -> Option<OwnMoves> {
        let bcm = self.command.bcm().form.clone().map(|form| {
            let own = Arc::clone(self.command.bcm());
            self.command.swap_base(form);
            own
        });
        let bac = self.mob_action.bac().form.clone().map(|form| {
            let own = Arc::clone(self.mob_action.bac());
            self.mob_action.swap_bac(form);
            own
        });
        (bcm.is_some() || bac.is_some()).then_some(OwnMoves { bcm, bac })
    }

    fn own_body(&self) -> OwnBody {
        OwnBody {
            base: self.base_stats(),
            body: self.body,
            shape: self.shape,
            view_height: self.view_height,
            center_height: self.center_height,
            reach: self.reach,
            size_class: self.size_class,
            build: self.build,
        }
    }

    /// Turns the fighter into another character (`Mob::Func0E7A00`,
    /// 0x1400e7a00). The size of its gauges stays, as what is in them does.
    fn become_chara(&mut self, chara: &FormChara, own: &OwnBody) {
        let base = chara.stats.map_or(own.base, |stats| CharaStats {
            health: own.base.health,
            ki: own.base.ki,
            stamina: own.base.stamina,
            ..stats
        });
        self.set_own_body(&OwnBody {
            base,
            body: chara.body,
            shape: chara.shape,
            view_height: chara.view_height,
            center_height: chara.center_height,
            reach: chara.reach,
            size_class: chara.size_class,
            build: chara.build,
        });
        self.command.swap_all(Arc::clone(&chara.bcm));
        self.swap_character(Arc::clone(&chara.bac));
    }

    fn set_own_body(&mut self, own: &OwnBody) {
        // The feet stay, and so does the place, which is measured from them.
        self.body = own.body;
        self.shape = own.shape;
        self.view_height = own.view_height;
        self.center_height = own.center_height;
        self.reach = own.reach;
        self.size_class = own.size_class;
        self.build = own.build;
        self.set_base_stats(own.base);
    }

    fn swap_character(&mut self, bac: Arc<BacSet>) {
        if !self.mob_action.swap_character(bac) {
            self.play(0);
        }
    }

    /// `Mob::RevertForm` (0x1400c9a20).
    pub(crate) fn revert_form(&mut self) {
        let Some(form) = self.form.take() else { return };
        self.end_awoken_souls();
        if matches!(form.kind, kind::OVERCOME | kind::OVERCOME_TIMED) {
            self.skill_seals.release(AWOKEN_SLOT as usize);
        }
        if let Some((_, own)) = form.chara {
            self.set_own_body(&own);
            let base = own.base;
            self.apply_bonuses(&base);
            if let Some(OwnMoves { bcm, bac }) = form.own_moves {
                if let Some(bcm) = bcm {
                    self.command.swap_all(bcm);
                }
                if let Some(bac) = bac {
                    self.swap_character(bac);
                }
            }
            return;
        }
        self.apply_bonuses(&form.base);
        if let Some(OwnMoves { bcm, bac }) = form.own_moves.clone() {
            if let Some(bcm) = bcm {
                self.command.swap_base(bcm);
            }
            if let Some(bac) = bac {
                self.mob_action.swap_bac(bac);
            }
        }
        let action = self.mob_action.action_id() - self.mob_action.bac().share_base;
        if matches!(self.state.id, MobStateId::Fw | MobStateId::ShootingFw)
            && form.idles().is_some_and(|ids| ids.contains(&action))
        {
            self.change_state(self.state.id);
        } else if self.state.id == MobStateId::Run {
            self.play(action);
        }
    }

    /// Ends the transformation when it has run out of what it lives on, and a
    /// stage that lasts for a while only when that is over
    /// (`Mob::Func0EAA10`, 0x1400eaa10).
    pub(crate) fn tick_form(&mut self) {
        if self.form.is_none() {
            return;
        }
        // Not in the middle of the skill itself.
        if self.mob_action.active_skill_slot() == AWOKEN_SLOT {
            return;
        }
        if let Some(left) = self.form.as_mut().and_then(|f| f.frames_left.as_mut()) {
            *left -= 1.0;
            if *left <= 0.0 {
                self.start_stage(AWOKEN_SLOT, 0, 0.0);
                return;
            }
        }
        let Some(form) = self.form.as_deref() else {
            return;
        };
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
            || (form.ends_when_hit() && state.is_damage_state())
            || (form.kind == kind::ON_POLE && state == MobStateId::CmnReaction)
            || self.statuses.is_sealed();
        if !ends {
            return;
        }
        if exhausted && !broken {
            let is_struck = matches!(state, MobStateId::JustGuardDamage | MobStateId::Dokabaki);
            if state.is_damage_state() || is_held || is_struck {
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
            frames_left,
            own_moves,
            chara,
        } = self;
        kind.checksum(h);
        stage.checksum(h);
        part_set.checksum(h);
        hash_stats(base, h);
        hash_stats(bonus, h);
        items.checksum(h);
        if let Some(left) = frames_left {
            left.checksum(h);
        }
        own_moves.is_some().checksum(h);
        chara.map(|(stage, _)| stage).checksum(h);
        if let Some((_, own)) = chara {
            hash_stats(&own.base, h);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bac::{BacFunction, BacItemHeader, BacTypeItems};
    use toki_formats::chara_stats::HitRates;
    use toki_formats::power_up::{ALWAYS, ItemEffect, PowerUp, PowerUpItem, PowerUps, effect_kind};
    use toki_formats::skill::{AwokenNames, Transformation};

    use super::*;
    use crate::damage::tests::{build_bdm, combat_world};
    use crate::fighter::stamina_cost;
    use crate::mob_action::{BacSet, slot};
    use crate::scenario::{demo_bac, demo_bcm};
    use crate::{BattleWorld, PlayerInput, Simulation};

    /// The power-up of the first stage; the second one's is the next.
    const STAGE_1: i32 = 100;
    const BUFF: i32 = 12;
    fn attack(share: f32) -> StatBonus {
        StatBonus {
            attack: HitRates {
                basic_melee: share,
                ..HitRates::ZERO
            },
            ..StatBonus::ZERO
        }
    }

    #[test]
    fn the_palette_names_the_stage_that_comes_next() {
        let mut w = world(0);
        let mut name = |number, stages, stage: Option<i16>, ki| {
            let f = &mut w.fighters[0];
            let mut set = BacSet::clone(f.mob_action.bac());
            let info = set.skill_info[AWOKEN_SLOT as usize].as_mut().unwrap();
            info.number = number;
            info.transformation = Some(Transformation::new(0, stages, 100, 0));
            info.awoken_names = Some(AwokenNames {
                stages: ["1", "2", "3"].map(|s| Some(s.to_owned())),
                release: Some("back".to_owned()),
            });
            f.set_bac(set.into());
            f.revert_form();
            if let Some(stage) = stage {
                f.start_form(stage, stage, None, STAGE_1);
            }
            f.ki = ki;
            f.awoken_skill_name().unwrap().to_owned()
        };
        // Super Saiyan to Super Saiyan 3.
        let mut goku = |stage, ki| name(9, 3, stage, ki);
        assert_eq!(goku(None, 0.0), "1");
        assert_eq!(goku(None, 399.0), "1");
        assert_eq!(goku(None, 400.0), "2");
        assert_eq!(goku(None, 500.0), "3");
        assert_eq!(goku(Some(0), 399.0), "back");
        assert_eq!(goku(Some(0), 400.0), "2");
        assert_eq!(goku(Some(1), 400.0), "back");
        assert_eq!(goku(Some(1), 500.0), "3");
        assert_eq!(goku(Some(2), 700.0), "back");
        // With one stage there is only the way back.
        assert_eq!(name(7, 1, None, 700.0), "1");
        assert_eq!(name(7, 1, Some(0), 700.0), "back");
        // No second stage in GT.
        assert_eq!(name(40, 3, None, 499.0), "1");
        assert_eq!(name(40, 3, Some(0), 499.0), "back");
        // One stage at a time.
        assert_eq!(name(800, 2, None, 700.0), "1");
        assert_eq!(name(800, 2, Some(0), 499.0), "back");
        assert_eq!(name(800, 2, Some(0), 500.0), "2");
        assert_eq!(name(2260, 2, Some(1), 700.0), "back");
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
    fn a_form_can_have_moves_of_its_own() {
        const ATTACK: i32 = 200;
        let mut w = world(0);
        let mut commands = BcmSet::with_base(demo_bcm());
        commands.set_form_commands(demo_bcm());
        w.fighters[0].set_bcm(Arc::new(commands));
        // The form's file has an attack that the own one lacks.
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        let mut actions = demo_bac();
        let mut nothing = actions.entries[30].clone();
        nothing.types.clear();
        actions.entries.resize(ATTACK as usize, nothing);
        actions.entries.push(demo_bac().entries[30].clone());
        set.set_form_actions(actions, None);
        w.fighters[0].set_bac(Arc::new(set));
        let own = w.fighters[0].command.bcm().clone();
        let has = |w: &BattleWorld| {
            let found = w.fighters[0].mob_action.bac().resolve(ATTACK);
            found.is_some_and(|(file, _)| file == slot::CHARA)
        };
        assert!(!has(&w));

        enter(&mut w, 0, 0);
        assert!(has(&w));
        assert!(!Arc::ptr_eq(w.fighters[0].command.bcm(), &own));
        // A later stage keeps them.
        enter(&mut w, 0, 1);
        assert!(has(&w));

        // An attack that is under way goes on, but it cannot start again.
        w.fighters[0].start_action(ATTACK);
        w.fighters[0].revert_form();
        assert!(!has(&w));
        assert!(w.fighters[0].mob_action.entry().is_some());
        w.fighters[0].change_state(MobStateId::Fw);
        assert!(!has(&w));
        assert!(Arc::ptr_eq(w.fighters[0].command.bcm(), &own));

        // The game loads them for the first stage only.
        enter(&mut w, 0, 1);
        assert!(!has(&w));
    }

    #[test]
    fn a_form_can_take_skills_away_until_it_ends() {
        let mut w = world(0x0b);
        let mut set = BacSet::clone(w.fighters[0].mob_action.bac());
        let super1 = set.base_ids[slot::SKILL0];
        set.slots[slot::SKILL0] = Some(demo_bac());
        let rig = set.rig.clone();
        set.set_form_skills(&vec![(0, None)], rig.as_ref());
        w.fighters[0].mob_action.set_bac(Arc::new(set));
        let has = |w: &BattleWorld| {
            let action = &w.fighters[0].mob_action;
            let has_awoken = action.bac().slots[slot::SKILL0 + AWOKEN_SLOT as usize].is_some();
            assert!(has_awoken);
            action.bac().resolve(super1).is_some()
        };
        assert!(has(&w));
        enter(&mut w, 0x0b, 0);
        assert!(!has(&w));
        // The files change with the next action.
        w.fighters[0].change_state(MobStateId::Fw);
        assert!(w.fighters[0].mob_action.has_form_skills());
        w.fighters[0].revert_form();
        assert!(has(&w));
        w.fighters[0].change_state(MobStateId::Fw);
        assert!(!w.fighters[0].mob_action.has_form_skills());
    }

    #[test]
    fn who_stands_on_the_pole_is_never_on_the_ground() {
        let mut w = world(kind::ON_POLE);
        wait(&mut w, 2);
        assert!(w.fighters[0].on_ground());
        enter(&mut w, kind::ON_POLE, 0);
        wait(&mut w, 30);
        let f = &w.fighters[0];
        assert!(!f.on_ground() && f.in_air());
        assert!((f.altitude() - 0.8).abs() < 1e-4, "{}", f.altitude());
    }

    #[test]
    fn a_giant_has_larger_bones_and_goes_further() {
        let mut set = BacSet::clone(world(0).fighters[0].mob_action.bac());
        let mut giant = set.rig.clone().unwrap();
        giant.scale_base([6.0; 3]);
        set.set_form_actions(demo_bac(), Some(giant));
        let form = set.form.as_ref().unwrap();
        assert_eq!((set.root_scale, form.root_scale), ([1.0; 3], [6.0; 3]));
        let head = |set: &BacSet| {
            let rig = set.rig.as_ref().unwrap();
            let bone = rig.slot(crate::pose::SLOT_PELVIS).unwrap();
            let at = rig.global(bone, &[], 0.0, 0, glam::Quat::IDENTITY).position;
            at[1]
        };
        assert!((head(form) - 6.0 * head(&set)).abs() < 1e-4);
    }

    /// A world whose first fighter turns into someone else in each stage. The
    /// second one lacks the skills.
    fn world_with_charas() -> BattleWorld {
        let mut w = world(0x23);
        let f = &mut w.fighters[0];
        let mut stats = f.base_stats();
        stats.attack.basic_melee *= 2.0;
        stats.health *= 2.0;
        let mut chara = FormChara {
            bcm: Arc::new(BcmSet::with_base(demo_bcm())),
            bac: Arc::clone(f.mob_action.bac()),
            stats: Some(stats),
            body: Body {
                height: 3.0,
                radius: 1.0,
            },
            shape: BodyShape {
                own_hits: 2.0,
                ..BodyShape::USUAL
            },
            view_height: 2.5,
            center_height: 1.4,
            reach: 1.5,
            size_class: 5,
            build: 8,
            camera: None,
        };
        let first = chara.clone();
        let mut bac = BacSet::clone(&chara.bac);
        bac.slots[slot::SKILL0 + AWOKEN_SLOT as usize] = None;
        (chara.bac, chara.reach) = (Arc::new(bac), 1.7);
        f.form_charas = Arc::new(vec![(0, first), (1, chara)]);
        w
    }

    #[test]
    fn a_form_can_be_another_character() {
        let mut w = world_with_charas();
        let plain = Simulation::checksum(&w);
        let before = w.fighters[0].clone();
        let forms = Arc::clone(&before.form_charas);
        w.fighters[0].health = 300.0;

        enter(&mut w, 0x23, 0);
        let f = &w.fighters[0];
        assert_eq!(f.form().unwrap().chara(), Some(0));
        assert_eq!((f.body, f.size_class, f.build), (forms[0].1.body, 5, 8));
        assert_eq!((f.view_height, f.reach), (2.5, 1.5));
        assert_eq!(f.shape.own_hits, 2.0);
        assert!(Arc::ptr_eq(f.command.bcm(), &forms[0].1.bcm));
        assert!(Arc::ptr_eq(f.mob_action.bac(), &forms[0].1.bac));
        // Its attack, with the bonus of the form; its own gauges.
        let own = before.base_stats();
        assert_eq!(
            f.base_stats().attack.basic_melee,
            2.0 * own.attack.basic_melee
        );
        assert_eq!((f.health, f.base_stats().health), (300.0, own.health));

        enter(&mut w, 0x23, 1);
        assert_eq!(w.fighters[0].reach, 1.7);
        assert!(Arc::ptr_eq(w.fighters[0].mob_action.bac(), &forms[1].1.bac));

        // It goes back to what it was at first, not to the first stage.
        w.fighters[0].revert_form();
        let f = &w.fighters[0];
        assert_eq!((f.body, f.reach), (before.body, before.reach));
        assert_eq!(f.shape, before.shape);
        assert_eq!((f.size_class, f.build), (before.size_class, before.build));
        assert_eq!(f.base_stats(), own);
        assert!(Arc::ptr_eq(f.command.bcm(), before.command.bcm()));
        assert!(Arc::ptr_eq(f.mob_action.bac(), before.mob_action.bac()));
        w.fighters[0].health = before.health;
        assert_eq!(Simulation::checksum(&w), plain);
    }

    #[test]
    fn the_action_goes_on_in_the_other_character() {
        let mut w = world_with_charas();
        let skill = w.fighters[0].mob_action.bac().base_ids[slot::SKILL0 + AWOKEN_SLOT as usize];
        w.fighters[0].enter_skill(skill, &Default::default());
        wait(&mut w, 6);
        let f = &w.fighters[0];
        assert_eq!(f.form_chara().unwrap().reach, 1.5);
        assert_eq!(f.mob_action.action_id(), skill);
        assert!(f.mob_action.frame() > 0);
        // One that the other character lacks makes it stand.
        enter(&mut w, 0x23, 1);
        let action = &w.fighters[0].mob_action;
        assert_eq!(action.action_id(), action.bac().share_base);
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

    #[test]
    fn actions_give_no_stamina_in_kaioken_but_items_do() {
        let gained = |kind| {
            let mut w = world(kind);
            enter(&mut w, kind, 0);
            w.fighters[0].stamina = 50.0;
            w.fighters[0].gain_stamina_from_action(20.0);
            w.fighters[0].stamina - 50.0
        };
        for (kind, amount) in [(4, 0.0), (5, 0.0), (6, 0.0), (0x14, 20.0), (0, 20.0)] {
            assert_eq!(gained(kind), amount, "kind {kind:#x}");
        }

        let mut w = world(4);
        w.fighters[0].stamina = 50.0;
        let gain = item(effect_kind::STAMINA, ALWAYS, -1, 0.5);
        enter_with(&mut w, [gain, None]);
        enter(&mut w, 4, 0);
        assert_eq!(w.fighters[0].form().map(Form::kind), Some(4));
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].form().map(Form::kind), Some(4));
        assert!(w.fighters[0].stamina > 50.0);
    }

    /// An item with one effect.
    fn item(kind: i32, condition: i32, times: i32, amount: f32) -> Option<PowerUpItem> {
        let bonus = StatBonus::ZERO;
        let effect = ItemEffect {
            kind,
            condition,
            times,
            amount,
            values: [-1.0; 6],
            amounts: [amount, 0.0, 0.0, 0.0, 0.0, 0.0],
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

        // One that waits for something unknown does nothing.
        enter_with(&mut w, [item(effect_kind::HEALTH, 999, -1, -0.5), None]);
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, 50.0);
    }

    #[test]
    fn low_health_comes_back_while_the_fighter_does_nothing() {
        let mut w = world(0);
        let heals = item(effect_kind::HEALTH, condition::HEALTH_LOW_AND_FREE, -1, 0.5);
        let heals = heals.map(|mut i| {
            i.effects[0].as_mut().unwrap().values[0] = 50.0;
            i
        });
        enter_with(&mut w, [heals, None]);
        let half = w.fighters[0].max_health / 2.0;
        w.fighters[0].health = half + 1.0;
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, half + 1.0);
        w.fighters[0].health = half - 100.0;
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, half - 95.0);
        // It ends once there is more than half.
        w.fighters[0].health = half;
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, half + 0.5);

        // Not while it reels from a blow or uses a skill.
        w.fighters[0].health = 100.0;
        w.fighters[0].state.id = MobStateId::Damage;
        w.fighters[0].tick_items();
        w.fighters[0].state.id = MobStateId::Skill;
        w.fighters[0].tick_items();
        assert_eq!(w.fighters[0].health, 100.0);
        w.fighters[0].state.id = MobStateId::Guard;
        w.fighters[0].tick_items();
        assert_eq!(w.fighters[0].health, 100.5);
    }

    #[test]
    fn one_effect_can_change_all_gauges() {
        let mut w = world(0);
        let all = item(effect_kind::ALL_GAUGES, ALWAYS, -1, -0.5).map(|mut i| {
            i.effects[0].as_mut().unwrap().amounts = [-0.5, 0.0, 5.0, 0.0, 0.0, 0.0];
            i
        });
        enter_with(&mut w, [all, None]);
        w.fighters[0].health = 100.0;
        w.fighters[0].ki = 0.0;
        wait(&mut w, 10);
        assert_eq!((w.fighters[0].health, w.fighters[0].ki), (95.0, 50.0));
        w.fighters[0].health = 1.5;
        wait(&mut w, 10);
        assert_eq!(w.fighters[0].health, 1.0);
        assert!(!w.fighters[0].stats.ko);
    }

    #[test]
    fn the_second_stage_goes_back_and_its_skill_waits() {
        const SLOT: usize = AWOKEN_SLOT as usize;
        let mut w = world(kind::OVERCOME);
        let f = &mut w.fighters[0];
        f.start_stage(AWOKEN_SLOT, 0, 0.0);
        assert_eq!(f.form().unwrap().frames_left(), None);
        f.start_stage(AWOKEN_SLOT, 1, 0.5);
        f.skill_seals.seal(SLOT, 1.0);
        assert!(!f.can_use_skill(SLOT));
        assert_eq!(f.form().unwrap().kind(), kind::OVERCOME_TIMED);
        wait(&mut w, 29);
        assert_eq!(w.fighters[0].form().unwrap().stage(), 1);
        wait(&mut w, 1);
        let form = w.fighters[0].form().unwrap();
        assert_eq!((form.kind(), form.stage()), (kind::OVERCOME, 0));
        assert!((power(&w) - 1.1).abs() < 1e-6);
        wait(&mut w, 29);
        assert!(w.fighters[0].skill_seals.is_sealed(SLOT));
        assert_eq!(w.fighters[0].recharged_skill(), None);
        wait(&mut w, 1);
        assert!(!w.fighters[0].skill_seals.is_sealed(SLOT));
        assert_eq!(w.fighters[0].recharged_skill(), Some(("", 0)));
        wait(&mut w, 330);
        assert_eq!(w.fighters[0].recharged_skill(), None);

        // The end of the transformation frees the skill, without a word.
        let f = &mut w.fighters[0];
        f.skill_seals.seal(SLOT, 1.0);
        f.revert_form();
        assert!(!f.skill_seals.is_sealed(SLOT));
        wait(&mut w, 1);
        assert_eq!(w.fighters[0].recharged_skill(), None);
    }

    #[test]
    fn the_time_of_a_stage_stands_still_during_its_skill() {
        let mut w = world(kind::OVERCOME);
        let f = &mut w.fighters[0];
        f.start_stage(AWOKEN_SLOT, 1, 11.0);
        let skill = f.mob_action.bac().base_ids[slot::SKILL0 + AWOKEN_SLOT as usize];
        f.start_action(skill);
        f.tick_form();
        assert_eq!(f.form().unwrap().frames_left(), Some(660.0));
        f.start_action(0);
        f.tick_form();
        assert_eq!(f.form().unwrap().frames_left(), Some(659.0));
        // Other kinds have no time, whatever the action says.
        let mut w = world(0);
        w.fighters[0].start_stage(AWOKEN_SLOT, 1, 11.0);
        assert_eq!(w.fighters[0].form().unwrap().frames_left(), None);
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
