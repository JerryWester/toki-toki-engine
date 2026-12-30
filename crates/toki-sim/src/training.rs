//! The settings of training mode: gauges that fill by themselves, and what the
//! opponent does.
//!
//! The decomp lacks most of `TrainingEvent`, so the rules are read from
//! `DBXV2.exe` (0x14018c610 to 0x140193200) and from the game's own
//! `training_ai.tai` and `TRN.bai`, which say what each CPU Status does. The
//! amounts are those of `MobStateUtil::GetHealthPerFrame` and its siblings.

use glam::Vec3;
use toki_formats::power_up::effect_kind;

use crate::ai::AiChoice;
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::hit::FROM_BEHIND;
use crate::input::{PlayerInput, buttons};
use crate::mob_state::MobStateId;
use crate::mob_stats::{GAUGE_BAR, MobStats};
use crate::skill_seal::SkillSeals;
use crate::status::{forbidden, free};
use crate::{BattleWorld, math};

/// What auto-recovery gives per tick, and what unlimited does.
const RECOVERY: f32 = 10.0;
const REFILL: f32 = 9999.0;
/// The share of the full health that Danger leaves.
const DANGER: f32 = 0.24;
/// The share of the health a fighter gets up with after a KO.
const REVIVED_HEALTH: f32 = 0.2;

/// Ticks that a skill's buttons are held.
const SKILL_PRESS: u16 = 20;
/// Ticks that the guard stays up after a hit, and after a guarded one.
const GUARD_AFTER_HIT: u16 = 90;
const GUARD_AFTER_GUARD: u16 = 60;
/// Ticks that the opponent moves to turn to a target behind it.
const TURN_TICKS: u16 = 2;

/// Buttons as the AI presses them, `s_buttons` of `AIBehaviorFootwork::Press`.
const SUPERS: [u32; 4] = [0x7_0111, 0x7_0212, 0x7_0414, 0x87_0810];
const ULTIMATES: [u32; 2] = [0x7_1031, 0x7_2032];
const EVASIVE: u32 = 0x87_8030;
const RECOVER: u32 = buttons::ASCEND | buttons::BOOST;

/// How a gauge fills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Refill {
    Normal,
    Unlimited,
    #[default]
    AutoRecovery,
}

impl Refill {
    pub const ALL: [Self; 3] = [Self::Normal, Self::Unlimited, Self::AutoRecovery];

    fn per_tick(self, is_idle: bool) -> f32 {
        match self {
            Self::Unlimited => REFILL,
            Self::AutoRecovery if is_idle => RECOVERY,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthRule {
    Refill(Refill),
    /// Both fighters start with little health.
    Danger,
}

impl HealthRule {
    pub const ALL: [Self; 4] = [
        Self::Refill(Refill::Normal),
        Self::Refill(Refill::Unlimited),
        Self::Refill(Refill::AutoRecovery),
        Self::Danger,
    ];
}

impl Default for HealthRule {
    fn default() -> Self {
        Self::Refill(Refill::default())
    }
}

/// How well the battle AI plays the opponent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiStrength {
    Weak,
    Normal,
    Strong,
    SuperStrong,
    /// Not in the game's menu: the way that a character fights in the 1-on-1
    /// battles of the Festival of Universes.
    Festival,
}

impl AiStrength {
    /// `training_ai.tai`, kind 3: sections of the common rules.
    fn choice(self, festival: i32) -> AiChoice {
        match self {
            Self::Weak => AiChoice::Section(132),
            Self::Normal => AiChoice::Section(138),
            Self::Strong => AiChoice::Section(146),
            Self::SuperStrong => AiChoice::Section(155),
            Self::Festival => AiChoice::Mode(festival),
        }
    }
}

/// What the opponent does. The game also lets a second player do it, which the
/// engine lacks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CpuStatus {
    #[default]
    Standing,
    Guard,
    /// Guards once it has been hit.
    GuardFromStart,
    AutoJustGuard,
    /// Uses the super or ultimate in this slot again and again.
    Super(u8),
    Ultimate(u8),
    /// Uses it to get out of combos.
    EvasiveSkill,
    ZVanish,
    Ai(AiStrength),
}

impl CpuStatus {
    /// In the order of the game's menu.
    pub const ALL: [Self; 17] = [
        Self::Standing,
        Self::Guard,
        Self::GuardFromStart,
        Self::AutoJustGuard,
        Self::Super(0),
        Self::Super(1),
        Self::Super(2),
        Self::Super(3),
        Self::Ultimate(0),
        Self::Ultimate(1),
        Self::EvasiveSkill,
        Self::ZVanish,
        Self::Ai(AiStrength::Weak),
        Self::Ai(AiStrength::Normal),
        Self::Ai(AiStrength::Strong),
        Self::Ai(AiStrength::SuperStrong),
        Self::Ai(AiStrength::Festival),
    ];

    /// `training_ai.tai`: an order comes again after more than this many ticks.
    fn delay(self) -> u16 {
        match self {
            Self::Super(_) => 240,
            Self::Ultimate(_) => 300,
            Self::ZVanish => 2,
            _ => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrainingSettings {
    pub health: HealthRule,
    pub stamina: Refill,
    pub ki: Refill,
    pub cpu: CpuStatus,
    /// The opponent always recovers from being knocked down.
    pub cpu_recovery: bool,
}

impl Default for TrainingSettings {
    fn default() -> Self {
        Self {
            health: HealthRule::default(),
            stamina: Refill::default(),
            ki: Refill::default(),
            cpu: CpuStatus::default(),
            cpu_recovery: true,
        }
    }
}

/// What the settings mean for one fighter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Perks {
    /// Skills cost nothing (`Mob +0x58`, bits `0x20000`, `0x40000` and
    /// `0x80000`). The ki of an awoken skill still has to be there.
    pub free_ki: bool,
    pub free_health: bool,
    pub free_stamina: bool,
    /// Guards and just guards without a button (`Mob +0x78 & 0x400`,
    /// `+0x58 & 0x100`).
    pub auto_guard: bool,
    pub auto_just_guard: bool,
    /// Gets back up after a KO.
    pub gets_up: bool,
}

/// A battle in training mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Training {
    settings: TrainingSettings,
    /// Ticks since the opponent's last order.
    waited: u16,
    /// What it holds, and for how many more ticks.
    press: Option<(u32, u16)>,
    /// Ticks that it still guards, and turns to its target.
    guard: u16,
    turn: u16,
    /// It decided on the last tick to recover, and presses the buttons now.
    recovers: bool,
    /// Its state on the last tick was the end of a recovery.
    was_recovering: bool,
}

impl Training {
    pub fn settings(&self) -> TrainingSettings {
        self.settings
    }
}

impl BattleWorld {
    /// Makes this a battle in training mode, or changes its settings.
    pub fn set_training(&mut self, settings: TrainingSettings) {
        self.training = Some(Training {
            settings,
            ..Training::default()
        });
        for index in 0..self.fighters.len() {
            if index != self.player_index {
                // Nothing of what it did before goes on.
                let festival = (self.fighters[index].ai_data.as_ref()).map_or(0, |ai| ai.festival);
                let choice = match settings.cpu {
                    CpuStatus::Ai(strength) => Some(strength.choice(festival)),
                    _ => None,
                };
                self.set_ai(index, choice);
            }
            let f = &mut self.fighters[index];
            if let Some(ai) = &mut f.ai {
                ai.set_recovery(settings.cpu_recovery);
            }
            if settings.health == HealthRule::Danger && !f.stats.ko {
                f.health = f.max_health * DANGER;
                f.stats.recoverable_hp = 0.0;
            }
        }
    }

    /// One tick of training mode, before the fighters move: fills the gauges
    /// and works the opponent's controls. Returns everyone's input.
    pub(crate) fn update_training(&mut self, inputs: &[PlayerInput]) -> Vec<PlayerInput> {
        let mut inputs = inputs.to_vec();
        inputs.resize(self.fighters.len(), PlayerInput::default());
        let Some(mut training) = self.training else {
            return inputs;
        };
        let settings = training.settings;
        for (index, input) in inputs.iter_mut().enumerate() {
            let is_cpu = index != self.player_index;
            let guards = matches!(settings.cpu, CpuStatus::Guard | CpuStatus::AutoJustGuard);
            let f = &mut self.fighters[index];
            f.perks = Perks {
                free_ki: settings.ki == Refill::Unlimited,
                free_health: settings.health == HealthRule::Refill(Refill::Unlimited),
                free_stamina: settings.stamina == Refill::Unlimited,
                auto_guard: is_cpu && guards,
                auto_just_guard: is_cpu && settings.cpu == CpuStatus::AutoJustGuard,
                gets_up: true,
            };
            f.refill(settings);
            if is_cpu && f.ai.is_none() {
                // The lock-on goes by it.
                f.is_played = false;
                *input = self.work_controls(&mut training, index);
            }
        }
        self.training = Some(training);
        inputs
    }

    /// Presses the opponent's buttons. Returns its stick.
    fn work_controls(&mut self, training: &mut Training, index: usize) -> PlayerInput {
        let way = self.lock_target_of(index).map(|target| {
            let way = self.fighters[target].position - self.fighters[index].position;
            Vec3::new(way.x, 0.0, way.z).normalize_or_zero()
        });
        let random = |world: &mut Self| world.rng.next_u32();
        let f = &self.fighters[index];
        let ended_recovery = training.was_recovering && f.state.id != MobStateId::DownRecovery;
        training.was_recovering = f.state.id == MobStateId::DownRecovery;

        if training.settings.cpu_recovery && f.waits_to_recover() {
            // The game gives the order after the fighters have moved (`BattleAI::vf02` in job
            // 18), and carries it out after they have moved again (`vf03`, job 17). So the
            // press comes a tick later than a player's could. Only a new press counts, so it
            // presses in every other tick.
            training.recovers = !training.recovers;
            if !training.recovers {
                self.fighters[index].command.inject_buttons(RECOVER);
                if random(self).is_multiple_of(3) {
                    return tilted(random(self) as u16);
                }
            }
            return PlayerInput::default();
        }
        training.recovers = false;

        let status = training.settings.cpu;
        if status == CpuStatus::GuardFromStart {
            return self.guard_after_hits(training, index, way, ended_recovery);
        }
        training.waited += 1;
        if training.waited > status.delay() {
            training.waited = 0;
            training.press = self.fighters[index].next_press(status);
        }
        if let Some((held, ticks)) = training.press {
            training.press = (ticks > 1).then_some((held, ticks - 1));
            self.fighters[index].command.inject_buttons(held);
        }
        PlayerInput::default()
    }

    fn guard_after_hits(
        &mut self,
        training: &mut Training,
        index: usize,
        way: Option<Vec3>,
        ended_recovery: bool,
    ) -> PlayerInput {
        use MobStateId::*;
        let f = &mut self.fighters[index];
        training.guard = match f.state.id {
            Damage | DamageAir | YorokeDamage | FloatDown | BlowDown | SpinDown => GUARD_AFTER_HIT,
            _ if ended_recovery => GUARD_AFTER_HIT,
            DamageGuard => GUARD_AFTER_GUARD,
            _ => training.guard.saturating_sub(1),
        };
        let is_behind = way.is_some_and(|way| way.dot(f.facing) < -FROM_BEHIND);
        if is_behind {
            training.turn = TURN_TICKS;
        }
        if training.turn > 0 {
            training.turn -= 1;
            return way.map_or(PlayerInput::default(), |way| {
                tilted(math::radians_to_bam16(math::atan2(way.x, way.z)))
            });
        }
        if training.guard > 0 {
            f.command.inject_buttons(buttons::GUARD);
        }
        PlayerInput::default()
    }
}

/// The stick all the way to this direction in the world.
fn tilted(direction: u16) -> PlayerInput {
    PlayerInput {
        stick_y: 127,
        camera_yaw: direction,
        ..PlayerInput::default()
    }
}

impl Fighter {
    /// What comes back by itself (the end of `Mob::Update`).
    fn refill(&mut self, settings: TrainingSettings) {
        let is_idle = self.state.id.is_idle();
        let is_hurt = self.state.id.is_damage_state();
        if let HealthRule::Refill(health) = settings.health {
            // `MobStateUtil::CanRecover`: unlimited health waits for the end
            // of the combo.
            let can_recover = match health {
                Refill::Unlimited => self.stats.combo_count == 0,
                _ => !is_hurt,
            };
            if can_recover {
                let amount = health.per_tick(is_idle);
                (self.stats).heal(&mut self.health, self.max_health, amount);
            }
        }
        if is_hurt {
            return;
        }
        MobStats::add_ki(&mut self.ki, self.max_ki, settings.ki.per_tick(is_idle));
        if !self.stats.is_stamina_broken() {
            let amount = settings.stamina.per_tick(is_idle);
            self.stamina = (self.stamina + amount).min(self.max_stamina);
        }
    }

    /// Is out, but gets up again (`MobExBehaviorDefault::vf09`): always in
    /// training, else once the revival gauge is full.
    pub(crate) fn gets_up(&self) -> bool {
        self.stats.ko && self.perks.gets_up || self.stats.is_revived()
    }

    /// The end of getting up after a KO (`MobShareStateWakeup::OnUpdate`,
    /// `Mob::vf60`).
    pub(crate) fn revive(&mut self) {
        let share = if self.stats.is_revived() {
            // `+0xe8` counts in percent, and 0 gives all of it.
            match self.stats.revive_health * 0.01 {
                share if share > 0.0 => share.min(1.0),
                _ => 1.0,
            }
        } else {
            REVIVED_HEALTH
        };
        self.stats.ko = false;
        self.stats.revival = 0.0;
        self.health = self.max_health * share;
        self.stats.recoverable_hp = 0.0;
        self.ki = 0.0;
        self.stamina = self.max_stamina;
        self.stats.stamina_break_frames = 0.0;
        self.stats.reset_combo();
        self.skill_seals = SkillSeals::default();
    }

    /// Knocked down and able to recover (0x140075c02 to 0x140075d55).
    pub(crate) fn waits_to_recover(&self) -> bool {
        !self.stats.ko && self.damage.recovery_lock <= 0.0 && self.is_knocked_down()
    }

    /// In a state that a recovery can end.
    pub(crate) fn is_knocked_down(&self) -> bool {
        use MobStateId::*;
        matches!(
            self.state.id,
            Bound | Down | DamageAir | FloatDown | BlowDown | SpinDown | LockSkillDamage
        )
    }

    /// What the opponent presses next, and for how many ticks (`TRN.bai`).
    fn next_press(&self, status: CpuStatus) -> Option<(u32, u16)> {
        let has_ki = |bars: f32| self.is_free(free::KI) || self.ki >= bars * GAUGE_BAR;
        // In a combo, with the stamina to get out.
        let escapes = |bars: f32| {
            self.state.id.is_damage_state()
                && !self.stats.is_stamina_broken()
                && (self.is_free(free::STAMINA) || self.stamina >= bars * GAUGE_BAR)
        };
        match status {
            CpuStatus::Super(slot) => {
                let held = *SUPERS.get(usize::from(slot))?;
                has_ki(1.0).then_some((held, SKILL_PRESS))
            }
            CpuStatus::Ultimate(slot) => {
                let held = *ULTIMATES.get(usize::from(slot))?;
                has_ki(3.0).then_some((held, SKILL_PRESS))
            }
            CpuStatus::EvasiveSkill => escapes(3.0).then_some((EVASIVE, 1)),
            CpuStatus::ZVanish => {
                let can_start = escapes(2.0) && self.command.can_vanish(&self.mob_view());
                can_start.then_some((buttons::ASCEND, 1))
            }
            _ => None,
        }
    }

    /// `MobStateUtil::GuardsByItself` (for a hit from the front).
    pub(crate) fn guards_by_itself(&self) -> bool {
        use MobStateId::*;
        let is_on = self.perks.auto_guard
            || (self.item_kinds())
                .any(|k| matches!(k, effect_kind::AUTO_GUARD | effect_kind::AUTO_JUST_GUARD));
        is_on
            && !self.statuses.forbids(forbidden::GUARD)
            && self.effect_armor().is_none()
            && !self.stats.is_stamina_broken()
            && (self.damage.cancel_locked
                || matches!(self.state.id, Fw | Run | ShootingFw | DamageGuard))
    }

    /// Whether a hit it can guard becomes a just guard by itself (`Mob::vf75`).
    pub(crate) fn just_guards_by_itself(&self, is_guarded: bool) -> bool {
        use MobStateId::*;
        (self.perks.auto_just_guard || self.item_kinds().any(|k| k == effect_kind::AUTO_JUST_GUARD))
            && self.guards_by_itself()
            && !matches!(self.state.id, Guard | DamageGuard)
            && match self.armor() {
                Some(2 | 3 | 0x13 | 0x14) => false,
                Some(5 | 0x15) => is_guarded,
                _ => true,
            }
    }
}

impl Perks {
    /// Whether commands cost nothing of a kind ([`free`]).
    pub(crate) fn has_free(&self, what: u32) -> bool {
        match what {
            free::KI => self.free_ki,
            free::HEALTH => self.free_health,
            _ => self.free_stamina,
        }
    }
}

impl Checksum for Perks {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            free_ki,
            free_health,
            free_stamina,
            auto_guard,
            auto_just_guard,
            gets_up,
        } = self;
        free_ki.checksum(h);
        free_health.checksum(h);
        free_stamina.checksum(h);
        auto_guard.checksum(h);
        auto_just_guard.checksum(h);
        gets_up.checksum(h);
    }
}

impl Checksum for TrainingSettings {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            health,
            stamina,
            ki,
            cpu,
            cpu_recovery,
        } = self;
        let place = |found: Option<usize>| found.unwrap_or(usize::MAX);
        place(HealthRule::ALL.iter().position(|v| v == health)).checksum(h);
        place(Refill::ALL.iter().position(|v| v == stamina)).checksum(h);
        place(Refill::ALL.iter().position(|v| v == ki)).checksum(h);
        place(CpuStatus::ALL.iter().position(|v| v == cpu)).checksum(h);
        cpu_recovery.checksum(h);
    }
}

impl Checksum for Training {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            settings,
            waited,
            press,
            guard,
            turn,
            recovers,
            was_recovering,
        } = self;
        settings.checksum(h);
        waited.checksum(h);
        press.map(|(held, _)| held).checksum(h);
        press.map(|(_, ticks)| ticks).checksum(h);
        guard.checksum(h);
        turn.checksum(h);
        recovers.checksum(h);
        was_recovering.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bcm::BcmFile;
    use toki_formats::bdm::damage_type;

    use super::*;
    use crate::command::{BcmSet, CommandResult};
    use crate::damage::tests::{build_bdm, combat_world, write_sub};
    use crate::input::buttons as btn;
    use crate::mob_action::{BacSet, slot};
    use crate::rollback::Simulation;
    use crate::scenario::{BcmSpec, build_bcm, demo_bac};

    /// Two fighters within reach. Action 20 of either lands one hit of this
    /// kind, which only does chip damage to a guard.
    fn world(kind: u16, settings: TrainingSettings) -> BattleWorld {
        let bdm = build_bdm(64, |_, version, raw| {
            let (kind, damage) = match version {
                toki_formats::bdm::state_index::GUARD => (damage_type::GUARD, 10),
                _ => (kind, 500),
            };
            let up = [0.0, 0.2, 0.0];
            write_sub(raw, kind, damage, 50, 0.05, 0.8, 0, 0, up, -0.01, 0);
        });
        let mut w = combat_world(bdm, |_| {});
        w.set_training(settings);
        w
    }

    fn with_cpu(cpu: CpuStatus) -> TrainingSettings {
        TrainingSettings {
            cpu,
            health: HealthRule::Refill(Refill::Normal),
            ..Default::default()
        }
    }

    fn run(w: &mut BattleWorld, ticks: usize) {
        for _ in 0..ticks {
            w.step(&[PlayerInput::default(); 2]);
        }
    }

    /// The first fighter hits the other. Says what came of it.
    fn hit(w: &mut BattleWorld) -> crate::ResolvedHit {
        w.fighters[0].enter_skill(20, &CommandResult::default());
        for _ in 0..40 {
            run(w, 1);
            if let Some(hit) = w.resolved_hits.first() {
                return hit.clone();
            }
        }
        panic!("no hit");
    }

    /// One command: these buttons start this action.
    fn command(buttons: u32, bac: i16) -> BcmFile {
        let root = BcmSpec {
            child: Some(1),
            ..Default::default()
        };
        let entry = BcmSpec {
            buttons,
            bac,
            receiver: 5,
            ..Default::default()
        };
        build_bcm(&[root, entry])
    }

    /// Gives a fighter a skill in this slot.
    fn learn(f: &mut Fighter, slot: usize, skill: BcmFile) {
        let mut set = BacSet::clone(f.mob_action.bac());
        set.slots[slot::SKILL0 + slot] = Some(demo_bac());
        f.set_bac(Arc::new(set));
        let mut commands = BcmSet::with_base(build_bcm(&[BcmSpec::default()]));
        commands.skills[slot] = Some(skill);
        f.set_bcm(Arc::new(commands));
    }

    #[test]
    fn auto_recovery_gives_ten_a_tick_to_who_stands_still() {
        let mut w = world(damage_type::NORMAL, TrainingSettings::default());
        run(&mut w, 1);
        for f in &mut w.fighters {
            (f.health, f.ki, f.stamina) = (1000.0, 0.0, 0.0);
            f.stats.stamina_regen_ground_idle = 0.0;
        }
        run(&mut w, 5);
        for f in &w.fighters {
            assert_eq!((f.health, f.ki, f.stamina), (1050.0, 50.0, 50.0));
        }
        w.fighters[0].state.id = MobStateId::Guard;
        w.fighters[1].state.id = MobStateId::Damage;
        for f in &mut w.fighters {
            f.refill(TrainingSettings::default());
            assert_eq!((f.health, f.ki, f.stamina), (1050.0, 50.0, 50.0));
        }
    }

    #[test]
    fn unlimited_gauges_are_full_again_after_the_combo() {
        let settings = TrainingSettings {
            health: HealthRule::Refill(Refill::Unlimited),
            ki: Refill::Unlimited,
            ..Default::default()
        };
        let mut w = world(damage_type::NORMAL, settings);
        let full = w.fighters[1].max_health;
        hit(&mut w);
        run(&mut w, 1);
        assert_eq!(w.fighters[1].state.id, MobStateId::Damage);
        assert_eq!(w.fighters[1].health, full - 500.0);
        run(&mut w, 120);
        assert_eq!(w.fighters[1].health, full);
        assert_eq!(w.fighters[0].ki, w.fighters[0].max_ki);
    }

    #[test]
    fn normal_gauges_stay_as_they_are() {
        let settings = TrainingSettings {
            health: HealthRule::Refill(Refill::Normal),
            stamina: Refill::Normal,
            ki: Refill::Normal,
            ..Default::default()
        };
        let mut w = world(damage_type::NORMAL, settings);
        w.fighters[0].health = 1000.0;
        w.fighters[0].ki = 7.0;
        run(&mut w, 60);
        assert_eq!((w.fighters[0].health, w.fighters[0].ki), (1000.0, 7.0));
    }

    #[test]
    fn danger_leaves_both_a_little_health_once() {
        let settings = TrainingSettings {
            health: HealthRule::Danger,
            ..Default::default()
        };
        let mut w = world(damage_type::NORMAL, settings);
        let least = w.fighters[0].max_health * 0.24;
        assert!(w.fighters.iter().all(|f| f.health == least));
        w.fighters[1].health += 5.0;
        run(&mut w, 30);
        assert_eq!(w.fighters[1].health, least + 5.0);
    }

    #[test]
    fn a_standing_opponent_takes_hits_and_a_guarding_one_does_not() {
        let mut w = world(damage_type::NORMAL, with_cpu(CpuStatus::Standing));
        assert!(!hit(&mut w).guarded);

        let mut w = world(damage_type::NORMAL, with_cpu(CpuStatus::Guard));
        let result = hit(&mut w);
        assert!(result.guarded && !result.just_guarded);
        assert_eq!(result.next_state, Some(MobStateId::DamageGuard));

        // Not from behind, and the player does not.
        w.fighters[1].state.id = MobStateId::Fw;
        assert!(w.fighters[1].guards_by_itself());
        assert_eq!(crate::hit::tests::state_from_behind(&w.fighters[1]), 3);
        assert!(!w.fighters[0].perks.auto_guard);
    }

    #[test]
    fn auto_just_guard_takes_no_damage() {
        let mut w = world(damage_type::NORMAL, with_cpu(CpuStatus::AutoJustGuard));
        let health = w.fighters[1].health;
        let result = hit(&mut w);
        assert!(result.just_guarded);
        assert_eq!(w.fighters[1].health, health);
        // The opponent of another status loses it.
        let mut w = world(damage_type::NORMAL, with_cpu(CpuStatus::AutoJustGuard));
        run(&mut w, 5);
        w.set_training(with_cpu(CpuStatus::Standing));
        assert!(!hit(&mut w).guarded);
    }

    #[test]
    fn guard_from_start_guards_after_the_first_hit() {
        let mut w = world(damage_type::NORMAL, with_cpu(CpuStatus::GuardFromStart));
        run(&mut w, 60);
        assert!(w.fighters[1].state.id.is_idle());
        assert!(!hit(&mut w).guarded);
        let mut guarded = 0;
        for _ in 0..200 {
            run(&mut w, 1);
            guarded += usize::from(w.fighters[1].state.id == MobStateId::Guard);
        }
        assert!((60..=120).contains(&guarded), "{guarded}");
        assert!(w.fighters[1].state.id.is_idle(), "and lets go again");
    }

    #[test]
    fn the_opponent_uses_its_skill_again_and_again() {
        let count = |ki: f32, ki_rule| {
            let mut settings = with_cpu(CpuStatus::Super(1));
            settings.ki = ki_rule;
            let mut w = world(damage_type::NORMAL, settings);
            learn(&mut w.fighters[1], 1, command(btn::SUPER2, 20));
            w.fighters[1].ki = ki;
            let mut starts = 0;
            let mut last = MobStateId::Fw;
            for _ in 0..700 {
                run(&mut w, 1);
                let f = &w.fighters[1];
                if f.state.id == MobStateId::Skill && last != MobStateId::Skill {
                    assert_eq!(f.mob_action.active_skill_slot(), 1);
                    starts += 1;
                }
                last = f.state.id;
            }
            starts
        };
        assert_eq!(count(500.0, Refill::Normal), 2);
        assert_eq!(count(0.0, Refill::Unlimited), 2);
        assert_eq!(count(50.0, Refill::Normal), 0);
    }

    #[test]
    fn evasive_and_vanish_get_out_of_a_combo() {
        let escape = |cpu, button, action: i16, stamina: f32| {
            let mut settings = with_cpu(cpu);
            settings.stamina = Refill::Normal;
            let mut w = world(damage_type::NORMAL, settings);
            let mut file = command(button, action);
            // Only while it is hit.
            file.entries[1].bac_entry_id_1c = 0x10;
            file.entries[1].stamina_cost = 100;
            let f = &mut w.fighters[1];
            match cpu {
                CpuStatus::EvasiveSkill => learn(f, 6, file),
                _ => f.set_bcm(Arc::new(BcmSet::with_base(file))),
            }
            w.fighters[1].stamina = stamina;
            hit(&mut w);
            let combo = w.fighters[1].state.id;
            assert!(combo.is_damage_state());
            (0..10).any(|_| {
                run(&mut w, 1);
                w.fighters[1].state.id == MobStateId::Skill
            })
        };
        let evasive = CpuStatus::EvasiveSkill;
        assert!(escape(evasive, btn::EVASIVE, 20, 400.0));
        assert!(!escape(evasive, btn::EVASIVE, 20, 250.0));
        let vanish = CpuStatus::ZVanish;
        assert!(escape(vanish, btn::JUMP, 0x19a, 250.0));
        assert!(!escape(vanish, btn::JUMP, 0x19a, 150.0));
        assert!(!escape(vanish, btn::JUMP, 20, 400.0), "no vanish");
        assert!(!escape(CpuStatus::Standing, btn::JUMP, 0x19a, 400.0));
    }

    #[test]
    fn the_opponent_only_recovers_if_told_to() {
        let recovers = |cpu_recovery| {
            let settings = TrainingSettings {
                cpu_recovery,
                ..with_cpu(CpuStatus::Standing)
            };
            let mut w = world(damage_type::BLOW_DOWN, settings);
            hit(&mut w);
            (0..90).any(|_| {
                run(&mut w, 1);
                w.fighters[1].state.id == MobStateId::DownRecovery
            })
        };
        assert!(recovers(true));
        assert!(!recovers(false));
    }

    #[test]
    fn a_fighter_gets_back_up_after_a_ko() {
        for kind in [damage_type::NORMAL, damage_type::BLOW_DOWN] {
            let settings = TrainingSettings {
                ki: Refill::Normal,
                ..with_cpu(CpuStatus::Standing)
            };
            let mut w = world(kind, settings);
            w.fighters[1].health = 100.0;
            hit(&mut w);
            assert!(w.fighters[1].stats.ko);
            let mut states = Vec::new();
            let mut staggers = 0;
            for _ in 0..900 {
                run(&mut w, 1);
                let f = &w.fighters[1];
                if states.last() != Some(&f.state.id) {
                    states.push(f.state.id);
                }
                // Defeated until it stands.
                assert_eq!(f.stats.ko, f.health == 0.0);
                staggers += usize::from(f.state.id == MobStateId::Stun);
                assert_ne!(f.state.id, MobStateId::Dead);
            }
            use MobStateId::*;
            assert!(states.pop().is_some_and(|last| last.is_idle()));
            assert!(states.ends_with(&[Down, Wakeup, Stun]), "{states:?}");
            assert!(staggers >= 180, "{staggers}");
            let f = &w.fighters[1];
            assert_eq!(f.health, f.max_health * 0.2);
            assert_eq!((f.ki, f.stamina), (0.0, f.max_stamina));
            assert!(!hit(&mut w).guarded, "and it can be hit again");
        }
    }

    #[test]
    fn a_battle_without_training_has_the_same_checksum_as_before() {
        // Neither the settings nor the perks count until there are some.
        let plain = BattleWorld::new_training_arena();
        let mut trained = plain.clone();
        trained.set_training(TrainingSettings::default());
        assert_ne!(Simulation::checksum(&plain), Simulation::checksum(&trained));
        trained.training = None;
        assert_eq!(Simulation::checksum(&plain), Simulation::checksum(&trained));
    }
}
