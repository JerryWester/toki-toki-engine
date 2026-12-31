//! Status effects: the blinding of a Solar Flare, sleep, electric shocks,
//! paralysis and time stops, which are states of their own that a hit puts its
//! victim in (`MobShareStateTaiyou` and its neighbours), and those that go on
//! whatever the fighter does: poison, slowness, a sealed awoken skill and being
//! turned into candy (`MobBadStatus`).
//!
//! Super Souls can keep them away, and forbid skills or guarding.
//!
//! Left out: the immunities of some characters of missions, and the states of
//! missions (hypnosis, catching the attack of a giant).

use glam::Vec3;
use toki_formats::bac::BacFunction;
use toki_formats::bdm::BdmSubEntry;
use toki_formats::bsa::BsaReflect;
use toki_formats::power_up::effect_kind;
use toki_formats::skill::AWOKEN_SLOT;

use crate::BattleWorld;
use crate::TICK_RATE_HZ;
use crate::checksum::{Checksum, StateHasher};
use crate::damage::calc_throw_velocity;
use crate::fighter::Fighter;
use crate::mob_action::functions;
use crate::mob_state::{MobStateId, classify_relative_dir4, cmn, pick};
use crate::shot::{ShotBank, ShotTime};

/// `BdmSubEntry::status` bits.
pub mod status_flags {
    pub const CANDY: u32 = 0x1;
    pub const STUN: u32 = 0x1_0000;
    pub const POISON: u32 = 0x2_0000;
    pub const SLOW: u32 = 0x4_0000;
    /// The awoken skill cannot be used.
    pub const SEAL: u32 = 0x10_0000;
}

/// A dodge that the playing action gives, and the stamina that it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AutoDodge {
    pub state: MobStateId,
    pub stamina: f32,
}

/// Statuses that a fighter is immune to (`Mob +0x6c`).
pub(crate) mod immune {
    pub const CANDY: u32 = 0x1;
    pub const STUN: u32 = 0x2;
    pub const POISON: u32 = 0x4;
    pub const SLOW: u32 = 0x8;
    /// Having to keep the target.
    pub const PROVOCATION: u32 = 0x10;
    pub const BLIND: u32 = 0x1_0000;
    pub const SHOCK: u32 = 0x2_0000;
    pub const SLEEP: u32 = 0x4_0000;
    pub const PARALYSIS: u32 = 0x8_0000;
    pub const STOP: u32 = 0x10_0000;
}

/// What a fighter may not do (`Mob +0x58`).
pub(crate) mod forbidden {
    pub const GUARD: u32 = 0x200;
    pub const SUPERS: u32 = 0x1000;
    pub const ULTIMATES: u32 = 0x2000;
    pub const EVASIVES: u32 = 0x4000;
    pub const AWOKEN: u32 = 0x800_0000;

    /// Awoken skills that nothing forbids, by their numbers: MGQ, BEQ, KFQ and
    /// VMQ (0x141486aa8).
    pub(super) const FREE_AWOKEN: [i32; 4] = [1511, 2082, 2321, 329];

    /// The bit for the skill in `slot`.
    pub(crate) fn skill(slot: usize) -> u32 {
        match slot {
            0..=3 => SUPERS,
            4 | 5 => ULTIMATES,
            6 => EVASIVES,
            8 => AWOKEN,
            _ => 0,
        }
    }
}

/// What commands do not cost a fighter (also `Mob +0x58`).
pub(crate) mod free {
    pub const KI: u32 = 0x2_0000;
    pub const HEALTH: u32 = 0x4_0000;
    pub const STAMINA: u32 = 0x8_0000;
    pub const ALL: u32 = KI | HEALTH | STAMINA;
}

/// Nobody can lock on to the fighter (`Mob +0x58` as well).
pub(crate) const UNSEEN_BIT: u32 = 0x10_0000;

/// The entry of the common hits that freezes a fighter without an attacker.
const FREEZE_HIT: i32 = 178;

/// What an effect of a Super Soul keeps away and forbids, as [`immune`] bits and
/// as [`forbidden`] and [`free`] bits (0x1400554a0, 0x14005f9b0).
pub(crate) fn limits_of(kind: i32) -> (u32, u32) {
    use effect_kind::*;
    match kind {
        NO_STATUSES => (
            immune::CANDY
                | immune::STUN
                | immune::POISON
                | immune::SLOW
                | immune::PROVOCATION
                | immune::SLEEP,
            0,
        ),
        NO_HOLDS => (
            immune::BLIND | immune::SHOCK | immune::PARALYSIS | immune::STOP,
            0,
        ),
        NO_SLEEP => (immune::SLEEP, 0),
        FREE_KI => (0, free::KI),
        FREE_HEALTH => (0, free::HEALTH),
        FREE_STAMINA => (0, free::STAMINA),
        FREE_COSTS => (0, free::ALL),
        UNSEEN => (0, UNSEEN_BIT),
        NO_GUARD => (0, forbidden::GUARD),
        NO_SUPERS => (0, forbidden::SUPERS),
        NO_ULTIMATES => (0, forbidden::ULTIMATES),
        NO_EVASIVES => (0, forbidden::EVASIVES),
        NO_AWOKEN => (0, forbidden::AWOKEN),
        NO_SKILLS => (
            0,
            forbidden::SUPERS | forbidden::ULTIMATES | forbidden::EVASIVES | forbidden::AWOKEN,
        ),
        _ => (0, 0),
    }
}

/// The health that poison goes by at most.
const POISON_MAX_HEALTH: f32 = 50_000.0;
/// Poison ends with this much health left.
const POISON_LAST_HEALTH: f32 = 1.0;
/// Frames that a stun lasts when no hit says so (`MobExBehaviorDefault::vf10`).
pub(crate) const DEFAULT_STUN_FRAMES: f32 = 180.0;
/// From this frame of the action on, the fighter sleeps.
const ASLEEP_FRAME: i32 = 138;
/// How hard a computer mashes the buttons at most, per frame.
const CPU_MASH: f32 = 0.166;

/// A skill that ends the shots that hit its fighter, up to a strength
/// (`Mob::StartReflect`, 0x1400da090). The game calls it reflecting, but
/// nothing flies back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Barrier {
    /// Category and number of the file of the shot that carries it.
    pub bank: (i32, i32),
    /// The speed that tells this shot that the barrier has fallen.
    pub scale: f32,
    /// The strongest shot that it stops.
    pub power: i16,
    pub supers: bool,
    pub ultimates: bool,
    pub evasives: bool,
    /// What it stops neither freezes anybody nor makes its fighter invincible.
    pub without_stop: bool,
}

impl Barrier {
    pub(crate) fn new(bank: &ShotBank, item: &BsaReflect) -> Self {
        // The game cuts the kind down to a byte.
        let kind = item.kind as u8;
        Self {
            bank: (i32::from(bank.category), bank.number),
            scale: item.scale,
            power: item.level as i16,
            supers: item.supers as u8 != 0,
            ultimates: matches!(kind, 1 | 3),
            evasives: matches!(kind, 2 | 3),
            without_stop: item.value14 as u8 != 0,
        }
    }

    /// `MobSub6430::Reflects`: whether its fighter is safe from a shot of this
    /// strength from the skill in `slot`.
    pub(crate) fn stops(&self, power: i16, slot: i32) -> bool {
        power <= self.power
            && match slot {
                0..=3 => self.supers,
                4 | 5 => self.ultimates,
                6 => self.evasives,
                8 => false,
                _ => true,
            }
    }

    /// Whether that shot ends too (`BsaRunner::HandleHit`), which those of
    /// evasive skills never do.
    pub(crate) fn ends(&self, power: i16, slot: i32) -> bool {
        slot != 6 && self.stops(power, slot)
    }

    /// Tells the shot that carries it to end.
    pub(crate) fn fall(&self) -> ShotTime {
        ShotTime {
            bank: Some(self.bank),
            scale: self.scale,
            duration: 0.0,
            by_speed: false,
        }
    }
}

/// The statuses of a fighter (`MobBadStatus`), and what the states that hits
/// put it in count (`MobShareState*Damage`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Statuses {
    /// Frames of 1/60 second until the fighter stops being candy.
    candy: Option<f32>,
    /// How long it staggers once it is up again.
    stun: Option<f32>,
    /// The health that poison takes per frame. Hits poison for good.
    poison: Option<f32>,
    /// What is added to the speeds, as a share of them. Also for good.
    slow: Option<f32>,
    /// Frames until the awoken skill works again; 0 is never.
    seal: Option<f32>,
    /// Frames until the state ends.
    hold_frames: f32,
    /// Mashing buttons takes this down, and the state ends at 0.
    mash: Option<f32>,
    /// How many times longer paralysis lasts in addition.
    pub(crate) paralysis_extra: f32,
    /// The sleeper is on its way up.
    waking: bool,
    /// [`immune`] bits.
    immune: u32,
    /// [`forbidden`] and [`free`] bits.
    forbidden: u32,
    /// The entry of the common hits that hits the fighter next, without an
    /// attacker.
    own_hit: Option<i32>,
    /// The fighter has to keep its target (`BadStatusProvocation`).
    provoked: bool,
    /// Status 0x17 (`Mob +0x60 & 4`).
    pub(crate) barrier: Option<Barrier>,
}

impl Statuses {
    pub fn is_candy(&self) -> bool {
        self.candy.is_some()
    }

    pub fn is_poisoned(&self) -> bool {
        self.poison.is_some()
    }

    pub fn is_slowed(&self) -> bool {
        self.slow.is_some()
    }

    pub fn is_provoked(&self) -> bool {
        self.provoked
    }

    pub(crate) fn is_immune(&self, to: u32) -> bool {
        self.immune & to != 0
    }

    pub fn is_immune_to_poison(&self) -> bool {
        self.is_immune(immune::POISON)
    }

    pub fn is_immune_to_slowness(&self) -> bool {
        self.is_immune(immune::SLOW)
    }

    /// Any of these [`forbidden`] bits.
    pub(crate) fn forbids(&self, what: u32) -> bool {
        self.forbidden & what != 0
    }

    /// Whether any skills cannot be used now because of a Super Soul.
    pub fn forbids_skills(&self) -> bool {
        self.forbids(!(forbidden::GUARD | free::ALL | UNSEEN_BIT))
    }

    pub(crate) fn forbidden(&self) -> u32 {
        self.forbidden
    }

    /// Puts all lasting statuses but the candy on, to show them in pictures.
    pub fn start_test_statuses(&mut self) {
        (self.poison, self.slow, self.seal) = (Some(0.0), Some(0.0), Some(0.0));
    }

    /// Whether the awoken skill is sealed.
    pub fn is_sealed(&self) -> bool {
        self.seal.is_some()
    }

    /// How long a stun lasts that starts now.
    pub(crate) fn stun_frames(&self) -> f32 {
        self.stun.unwrap_or(DEFAULT_STUN_FRAMES)
    }

    pub(crate) fn is_stunned(&self) -> bool {
        self.stun.is_some()
    }

    pub(crate) fn slow_rate(&self) -> f32 {
        self.slow.unwrap_or(0.0)
    }

    /// `MobBadStatus::OnStateChange`: a stun waits only while the fighter is
    /// on the ground.
    pub(crate) fn on_state_change(&mut self, state: MobStateId) {
        use MobStateId::*;
        if !matches!(state, Bound | Down | Wakeup | Stun) {
            self.stun = None;
        }
    }
}

impl MobStateId {
    /// Time stands still for the fighter.
    pub fn is_frozen(self) -> bool {
        matches!(self, Self::StopDamage | Self::TimeStopDamage)
    }

    /// A state that a status effect holds the fighter in, which another hit
    /// with the same effect does not start again (`Mob::vf76`).
    pub fn holds(self) -> bool {
        matches!(
            self,
            Self::ShockDamage
                | Self::SleepDamage
                | Self::ParalysisDamage
                | Self::StopDamage
                | Self::TimeStopDamage
        )
    }
}

impl Fighter {
    /// `Mob::StopReflect(0)`: a shot got through the barrier, which falls.
    pub(crate) fn break_barrier(&mut self) {
        if let Some(barrier) = self.statuses.barrier.take() {
            self.shooting.times.push(barrier.fall());
        }
    }

    /// What a hit does to the state of a fighter that is held already.
    pub(crate) fn keeps_state(&self, next: MobStateId, sub: &BdmSubEntry) -> bool {
        let again = next == MobStateId::ParalysisDamage && sub.mash > 0.0;
        self.state.id.holds() && self.state.id == next && !again
    }

    /// `Mob::ApplyHitStatus` (0x1400e6b10) and `MobBadStatus`' start.
    /// `can_be_candy`: some armour keeps that away.
    pub(crate) fn apply_hit_status(&mut self, sub: &BdmSubEntry, can_be_candy: bool) {
        let has = |flag| sub.status & flag != 0;
        let setting = self.stats.break_setting;
        if has(status_flags::CANDY) && can_be_candy && !self.statuses.is_immune(immune::CANDY) {
            self.statuses.candy = Some(setting.candy_seconds * TICK_RATE_HZ);
        }
        if has(status_flags::STUN) && !self.statuses.is_immune(immune::STUN) {
            let mashes = sub.mash > 0.0 && !self.stats.breaks_briefly();
            self.statuses.stun = Some(if mashes { sub.mash } else { sub.status_time });
        }
        if has(status_flags::POISON) {
            self.poison();
        }
        if has(status_flags::SLOW) {
            self.slow_down();
        }
        if has(status_flags::SEAL) {
            self.statuses.seal = Some(sub.status_time);
        }
    }

    /// Puts the fighter to sleep or freezes it, for the Super Souls that do so
    /// ([`effect_kind::SLEEP`], [`effect_kind::FREEZE`]): the game has a hit
    /// without an attacker do it (0x140063400).
    pub(crate) fn hit_itself(&mut self, kind: i32) {
        let (kept_away_by, entry) = match kind {
            effect_kind::SLEEP => (immune::SLEEP, self.stats.break_setting.sleep_hit),
            effect_kind::FREEZE => (immune::STOP, FREEZE_HIT),
            _ => return,
        };
        if !self.statuses.is_immune(kept_away_by) {
            self.statuses.own_hit = Some(entry);
        }
    }

    /// The hit that waits because of [`Self::hit_itself`].
    pub(crate) fn take_own_hit(&mut self) -> Option<i32> {
        self.statuses.own_hit.take()
    }

    /// Whether a blow meets a fighter that dodges by itself, does nothing else
    /// and has no lasting status (`Mob::vf75`, 0x1400cc64c). The decomp has the
    /// check of the state the wrong way round.
    pub(crate) fn dodges_blows(&self) -> bool {
        use MobStateId::{Fw, ShootingFw, SwaySkill};
        let statuses = &self.statuses;
        let is_free = statuses.stun.is_none() && !statuses.is_poisoned() && !statuses.is_slowed();
        is_free
            && matches!(self.state.id, Fw | ShootingFw | SwaySkill)
            && self.armor() != Some(8)
            && (self.item_kinds()).any(|k| k == effect_kind::DODGES)
    }

    /// `MobShareStateSwaySkill` (0x1401379e0).
    pub(crate) fn dodge(&mut self, second: bool) {
        self.sway(MobStateId::SwaySkill, &cmn::SWAY_SKILL, second);
    }

    /// Two moves for each side that a blow can come from. `second` picks one,
    /// but not the one that plays.
    fn sway(&mut self, state: MobStateId, moves: &[[i32; 2]; 4], second: bool) {
        let side = classify_relative_dir4(self.facing, -self.damage.hit_dir);
        let last = self.cur_action();
        let is_dodging = moves.iter().flatten().any(|m| *m == last);
        let moves = moves[usize::from(side)];
        let place = if is_dodging { last == moves[0] } else { second };
        self.change_state(state);
        self.play_or_finish(moves[usize::from(place)]);
    }

    /// The dodge of basic attacks that the action has on, as with Ultra
    /// Instinct (functions 0x43, 0x5f and 0x65; `MobAction.cpp`).
    fn auto_dodge(&self) -> Option<AutoDodge> {
        use MobStateId::{SwayAvater, SwayFok, SwayGks};
        let running = |function| self.mob_action.running_functions(function).last();
        let has_health = |percent: f32| {
            let most = percent.clamp(0.0, 100.0) * 0.01 * self.max_health;
            self.health > 0.0 && self.health <= most
        };
        let form = self.form().map(|f| f32::from(f.kind()));
        let dodge = |state, item: &BacFunction| AutoDodge {
            state,
            stamina: item.params[0],
        };
        let always = running(functions::DODGE).map(|i| dodge(SwayGks, i));
        let when_low = || {
            running(functions::DODGE_LOW_HEALTH)
                .filter(|i| has_health(i.params[1]))
                .map(|i| dodge(SwayFok, i))
        };
        let in_form = || {
            running(functions::DODGE_IN_FORM)
                .filter(|i| form == Some(i.params[2]) && has_health(i.params[1]))
                .map(|i| dodge(SwayAvater, i))
        };
        always.or_else(when_low).or_else(in_form)
    }

    /// [`Self::auto_dodge`] while nothing keeps the fighter from it
    /// (0x1400c3ae0).
    pub(crate) fn ready_dodge(&self) -> Option<AutoDodge> {
        let state = self.state.id;
        let statuses = &self.statuses;
        let is_held = state.is_damage_state()
            || matches!(state, MobStateId::StopDamage | MobStateId::TimeStopDamage)
            || statuses.stun.is_some()
            || statuses.is_poisoned()
            || statuses.is_slowed()
            || self.stats.is_stamina_broken();
        self.auto_dodge().filter(|_| !is_held)
    }

    /// `MobShareStateSwayGKS`, `FOK` and `Avater` (0x140137890, 0x140137740,
    /// 0x1401375a0).
    pub(crate) fn dodge_for_stamina(&mut self, dodge: AutoDodge, second: bool) {
        self.sway(dodge.state, &cmn::SWAY, second);
        self.state.sway_exhausts = (self.stats).drain_stamina(&mut self.stamina, dodge.stamina);
    }

    /// The last of the stamina is gone: the guard breaks after the dodge.
    pub(crate) fn sway_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let next = self.idle_once_finished()?;
        Some(if self.state.sway_exhausts {
            MobStateId::GuardBreak
        } else {
            next
        })
    }

    /// `Mob::vf57`: during a dodge, commands of receiver type 5 are refused
    /// for as long as another one could follow.
    pub(crate) fn is_swaying(&self) -> bool {
        match self.state.id {
            MobStateId::SwaySkill => self.item_kinds().any(|k| k == effect_kind::DODGES),
            state => self.auto_dodge().is_some_and(|d| d.state == state),
        }
    }

    pub(crate) fn sway_skill_update(&mut self) -> Option<MobStateId> {
        self.check_cancel_transition()
            .or_else(|| self.idle_once_finished())
    }

    /// Whether commands cost nothing of a kind ([`free`]).
    pub(crate) fn is_free(&self, what: u32) -> bool {
        self.perks.has_free(what) || self.statuses.forbids(what)
    }

    pub(crate) fn poison(&mut self) {
        if self.statuses.is_immune(immune::POISON) {
            return;
        }
        let health = self.max_health.min(POISON_MAX_HEALTH);
        self.statuses.poison = Some(health * self.stats.break_setting.poison / 6000.0);
    }

    pub(crate) fn slow_down(&mut self) {
        if self.statuses.is_immune(immune::SLOW) {
            return;
        }
        self.statuses.slow = Some(self.stats.break_setting.slow);
    }

    /// What the Super Souls keep away and forbid now (0x14005f7f0).
    fn update_limits(&mut self) {
        let own = (self.super_soul().into_iter()).flat_map(|s| s.active_kinds());
        let own = own.chain(self.item_kinds());
        let imposed = self.imposed.iter().flat_map(|i| i.active_kinds());
        let (immune, forbidden) = own
            .chain(imposed)
            .map(limits_of)
            .fold((0, 0), |a, b| (a.0 | b.0, a.1 | b.1));
        let awoken = self.mob_action.bac().skill_info[AWOKEN_SLOT].as_ref();
        let forbidden = if awoken.is_some_and(|s| forbidden::FREE_AWOKEN.contains(&s.number)) {
            forbidden & !forbidden::AWOKEN
        } else {
            forbidden
        };
        let before = self.statuses.forbidden;
        self.statuses.immune = immune;
        self.statuses.forbidden = if self.state.id == MobStateId::Skill {
            // A skill or an attack that plays can still be followed up, and
            // awoken skills stay forbidden until it is over (0x140120790).
            (forbidden & (before | forbidden::GUARD | free::ALL | UNSEEN_BIT))
                | (before & forbidden::AWOKEN)
        } else {
            forbidden
        };
        if immune & immune::CANDY != 0 && self.statuses.candy.is_some() {
            self.statuses.candy = Some(0.0);
        }
        if immune & immune::STUN != 0 {
            self.statuses.stun = None;
        }
        if immune & immune::POISON != 0 && self.statuses.poison.take().is_some() {
            self.end_poison();
        }
        if immune & immune::SLOW != 0 {
            self.statuses.slow = None;
        }
    }

    /// `MobBadStatus::Update`, once per tick, also in hitstop.
    pub(crate) fn tick_statuses(&mut self) {
        self.update_limits();
        if self.state.id != MobStateId::ParalysisDamage {
            self.statuses.paralysis_extra = 0.0;
        }
        if let Some(left) = &mut self.statuses.candy {
            *left -= 1.0;
            if *left < 0.0 {
                self.statuses.candy = None;
                self.damage.posture = 2;
                self.change_state(MobStateId::Down);
            }
        }
        if let Some(damage) = self.statuses.poison {
            if !self.stats.ko {
                self.stats.apply_damage_without_ko(
                    &mut self.health,
                    self.max_health,
                    damage,
                    false,
                );
            }
            if self.stats.ko || self.health <= POISON_LAST_HEALTH {
                self.statuses.poison = None;
                self.end_poison();
            }
        }
        if let Some(left) = self.statuses.seal
            && left > 0.0
        {
            self.statuses.seal = (left > 1.0).then_some(left - 1.0);
        }
    }

    /// `BadStatusPoison::End`: standing without a target starts over.
    fn end_poison(&mut self) {
        if self.state.id == MobStateId::Fw {
            self.change_state(MobStateId::Fw);
        }
    }

    /// Takes on the time of the last hit, as the states below do when they
    /// start.
    fn hold(&mut self) {
        self.statuses.hold_frames = self.damage.last_bdm_status_time;
        self.statuses.waking = false;
        let mash = self.damage.last_bdm_mash;
        self.statuses.mash = (mash > 0.0).then_some(mash);
    }

    // Taiyou (MobShareStateTaiyou.cpp) ------------------------------------

    pub(crate) fn taiyou_enter(&mut self) {
        self.play_or_finish(pick(cmn::BLINDED, self.in_air()));
    }

    /// Lasts as long as its action, whatever the hit says.
    pub(crate) fn taiyou_update(&mut self) -> Option<MobStateId> {
        self.check_cancel_transition()
            .or_else(|| self.idle_once_finished())
    }

    // ShockDamage (0x140133530 / 0x140133600) -----------------------------

    pub(crate) fn shock_damage_enter(&mut self) {
        self.hold();
        self.airborne = true;
        self.play_or_finish(cmn::SHOCKED);
    }

    pub(crate) fn shock_damage_update(&mut self) -> Option<MobStateId> {
        let next = self
            .check_cancel_transition()
            .or_else(|| self.idle_once_finished());
        if next.is_some() {
            return next;
        }
        if self.statuses.hold_frames <= 0.0 {
            return Some(self.check_movement_or_idle());
        }
        self.statuses.hold_frames -= 1.0;
        None
    }

    // SleepDamage (0x1401354d0 / 0x1401355e0) -----------------------------

    pub(crate) fn sleep_damage_enter(&mut self) {
        self.hold();
        self.pitch_to = 0.0;
        self.play_or_finish(pick(cmn::ASLEEP, self.in_air()));
    }

    pub(crate) fn sleep_damage_update(&mut self) -> Option<MobStateId> {
        let next = self
            .check_cancel_transition()
            .or_else(|| self.idle_once_finished());
        if next.is_some() {
            return next;
        }
        if self.mob_action.frame() >> 16 >= ASLEEP_FRAME {
            if self.statuses.hold_frames <= 0.0 && !self.statuses.waking {
                self.play_or_finish(cmn::WAKE);
                self.statuses.waking = true;
            }
            self.statuses.hold_frames -= 1.0;
        }
        None
    }

    // ParalysisDamage (0x140131210 / 0x1401312d0) -------------------------

    pub(crate) fn paralysis_damage_enter(&mut self) {
        self.hold();
        self.airborne = true;
        self.play_or_finish(cmn::PARALYZED);
    }

    pub(crate) fn paralysis_damage_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.cur_action() != cmn::PARALYZED {
            return self.idle_once_finished();
        }
        if self.statuses.hold_frames <= 0.0 {
            self.play_or_finish(cmn::PARALYZED_END);
        } else {
            // 0x1401312d0.
            self.statuses.hold_frames -= 1.0 / (1.0 + self.statuses.paralysis_extra);
        }
        None
    }

    // StopDamage and TimeStopDamage (0x1401369e0 / 0x140136d00 and
    // 0x140137df0 / 0x140137f60) ------------------------------------------

    /// The fighter stays as it is, in the middle of whatever it did.
    pub(crate) fn stop_enter(&mut self) {
        self.hold();
        self.path = None;
        self.preview_move = false;
        self.turn = 0.0;
        self.pitch_to = self.pitch;
        self.damage.reset_reaction_physics();
    }

    pub(crate) fn stop_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.state.id == MobStateId::StopDamage
            && let Some(left) = self.statuses.mash
        {
            let mashed = if self.ai.is_some() {
                self.damage.rng.next_f32() * CPU_MASH
            } else {
                self.command.mashed()
            };
            self.statuses.mash = Some(left - mashed);
            if left - mashed < 0.0 {
                return Some(self.check_movement_or_idle());
            }
        }
        if self.statuses.hold_frames <= 0.0 || self.stats.ko {
            return Some(self.check_movement_or_idle());
        }
        self.statuses.hold_frames -= 1.0;
        None
    }

    // CmnReaction (0x140124ce0 / 0x140124e00) -----------------------------

    /// The hit names the action, in the place of the time.
    pub(crate) fn cmn_reaction_enter(&mut self) {
        let action = self.damage.last_bdm_status_time as i32;
        self.play_or_finish(action);
        if action == cmn::REACTION_FALL && self.stats.last_attacker.is_some() {
            self.face_dir(-self.damage.hit_dir, true);
        }
    }

    pub(crate) fn cmn_reaction_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        let falls = self.damage.last_bdm_status_time as i32 == cmn::REACTION_FALL;
        if self.stats.ko && falls {
            return Some(MobStateId::FloatDown);
        }
        if !self.mob_action.is_current_anim_finished() {
            None
        } else if self.stats.ko {
            Some(MobStateId::Down)
        } else if falls {
            Some(MobStateId::Wakeup)
        } else {
            Some(self.check_movement_or_idle())
        }
    }

    // SquashDown (0x140135ab0 / 0x140135b20) ------------------------------

    /// Pressed flat. The game has the body on the ground at once and lets it
    /// fall the rest of the way; here it lands when it gets there.
    pub(crate) fn squash_down_enter(&mut self) {
        self.damage.posture = 1;
        self.play_or_finish(cmn::SQUASHED);
        if self.on_ground() {
            self.airborne = false;
        } else {
            self.start_fall();
        }
    }

    pub(crate) fn squash_down_update(&mut self) -> Option<MobStateId> {
        if let Some(next) = self.check_cancel_transition() {
            return Some(next);
        }
        if self.on_ground() {
            self.damage.launch_active = false;
            self.move_velocity = Vec3::ZERO;
            self.airborne = false;
        }
        self.mob_action
            .is_current_anim_finished()
            .then_some(MobStateId::Down)
    }

    // LargeShotDamage (0x1401301e0 / 0x140130270) -------------------------

    pub(crate) fn large_shot_damage_enter(&mut self) {
        if self.stamina <= 0.0 && !self.stats.is_stamina_broken() {
            self.stats
                .start_stamina_break(-1.0, &mut self.stamina, self.max_stamina);
        }
        self.play_or_finish(cmn::LARGE_SHOT);
    }

    pub(crate) fn large_shot_damage_update(&mut self) -> Option<MobStateId> {
        if self.cur_action() != cmn::LARGE_SHOT && self.mob_action.is_active() {
            return Some(MobStateId::Fw);
        }
        self.mob_action
            .is_current_anim_finished()
            .then_some(MobStateId::FloatDown)
    }

    // ---------------------------------------------------------------------

    fn idle_once_finished(&self) -> Option<MobStateId> {
        self.mob_action
            .is_current_anim_finished()
            .then(|| self.check_movement_or_idle())
    }

    /// Where a fighter without health goes that no hit throws any more.
    pub(crate) fn ko_fall(&self) -> Option<MobStateId> {
        self.stats.ko.then(|| {
            if self.in_air() {
                MobStateId::FloatDown
            } else {
                MobStateId::KuzureDown
            }
        })
    }

    /// Falls the way that the last hit threw it, if it did.
    pub(crate) fn start_fall(&mut self) {
        let (velocity, accel) = calc_throw_velocity(self, None, None, None);
        self.move_velocity = velocity;
        self.damage.launch_active = true;
        self.damage.air_saved_accel = accel;
        self.damage.air_delay_accel = Vec3::new(0.0, self.damage.last_bdm_gravity, 0.0);
        self.damage.launch_accel = accel;
    }
}

impl BattleWorld {
    /// Takes the seal off the targets of the fighters whose action does that
    /// (BAC function 0x38).
    pub(crate) fn lift_seals(&mut self) {
        for i in 0..self.fighters.len() {
            let lifts = std::mem::take(&mut self.fighters[i].lifts_seal);
            if lifts && let Some(target) = self.lock_target_of(i) {
                self.fighters[target].statuses.seal = None;
            }
        }
    }

    /// Fighters whose power-up makes them keep their target
    /// (`BadStatusProvocation`, 0x1400616e9): without one they take whoever hit
    /// them last, and the power-up ends with the target (0x14006e008).
    pub(crate) fn update_provocations(&mut self) {
        for i in 0..self.fighters.len() {
            let is_out = |who: usize| self.fighters.get(who).is_none_or(|f| f.stats.ko);
            let fighter = &self.fighters[i];
            let was_provoked = fighter.statuses.provoked;
            let mut target = fighter.lock_on;
            if !was_provoked {
                target = target.or(fighter.stats.last_attacker);
            }
            let target = target.filter(|who| !is_out(*who));
            let wants = fighter.is_to_keep_target();
            let provoked =
                wants && target.is_some() && !fighter.statuses.is_immune(immune::PROVOCATION);
            let fighter = &mut self.fighters[i];
            fighter.statuses.provoked = provoked;
            if provoked {
                fighter.lock_on = target;
            } else if wants {
                fighter.end_power_up();
            }
        }
    }
}

impl Checksum for Statuses {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            candy,
            stun,
            poison,
            slow,
            seal,
            hold_frames,
            mash,
            paralysis_extra,
            waking,
            immune,
            forbidden,
            own_hit,
            provoked,
            barrier,
        } = self;
        for value in [candy, stun, poison, slow, seal, mash] {
            value.checksum(h);
        }
        hold_frames.checksum(h);
        paralysis_extra.checksum(h);
        waking.checksum(h);
        // Recordings made before these existed still match.
        if (*immune, *forbidden) != (0, 0) {
            immune.checksum(h);
            forbidden.checksum(h);
        }
        if own_hit.is_some() {
            own_hit.checksum(h);
        }
        if *provoked {
            provoked.checksum(h);
        }
        if let Some(Barrier {
            bank,
            scale,
            power,
            supers,
            ultimates,
            evasives,
            without_stop,
        }) = barrier
        {
            bank.0.checksum(h);
            bank.1.checksum(h);
            scale.checksum(h);
            power.checksum(h);
            for flag in [supers, ultimates, evasives, without_stop] {
                flag.checksum(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bdm::damage_type;
    use toki_formats::power_up::StatBonus;
    use toki_formats::super_soul::{SoulEffect, SuperSoul, condition, target};

    use super::*;
    use crate::damage::tests::{build_bdm, combat_world, write_sub};
    use crate::input::buttons;
    use crate::rollback::SyncTest;
    use crate::scenario::ScriptedInputs;
    use crate::{BattleWorld, PlayerInput};

    const HIT: i32 = 20;
    /// The entry that hits the fighter once it is held.
    const NORMAL_HIT: i32 = 10;

    /// Two fighters in reach, the first of which can do this to the second.
    fn world(code: u16, status: u32, time: f32, mash: f32) -> BattleWorld {
        let bdm = build_bdm(64, |id, _, raw| {
            let special = id as i32 == HIT;
            let code = if special { code } else { damage_type::NORMAL };
            write_sub(raw, code, 10, 0, 0.0, 0.0, 0, 0, [0.0; 3], 0.0, 0);
            if special {
                raw[0x54..0x58].copy_from_slice(&status.to_le_bytes());
                raw[0x5C..0x60].copy_from_slice(&time.to_le_bytes());
                raw[0x60..0x64].copy_from_slice(&mash.to_le_bytes());
            }
        });
        combat_world(bdm, |_| {})
    }

    fn step(w: &mut BattleWorld, buttons: u32) {
        let input = PlayerInput {
            buttons,
            ..Default::default()
        };
        w.step(&[PlayerInput::default(), input]);
    }

    /// Has the first fighter attack until it hits.
    fn hit(w: &mut BattleWorld, action: i32) {
        w.fighters[1].damage.invincible_frames = 0.0;
        w.fighters[0].enter_skill(action, &Default::default());
        for _ in 0..40 {
            step(w, 0);
            if !w.resolved_hits.is_empty() {
                return;
            }
        }
        panic!("no hit");
    }

    fn victim(w: &BattleWorld) -> &Fighter {
        &w.fighters[1]
    }

    /// Ticks until the fighter leaves the state, while it presses a button in
    /// every other tick.
    fn lasts(w: &mut BattleWorld, mashed: u32) -> u32 {
        let state = victim(w).state.id;
        for tick in 0..2000 {
            step(w, if tick % 2 == 0 { mashed } else { 0 });
            if victim(w).state.id != state {
                return tick;
            }
        }
        panic!("{} does not end", state.name());
    }

    #[test]
    fn a_soul_can_put_its_owner_to_sleep_or_freeze_it() {
        use effect_kind::{FREEZE, NO_SLEEP, SLEEP};
        let after = |kinds: &[i32]| {
            let bdm = build_bdm(200, |entry, _, raw| {
                let code = match entry {
                    177 => damage_type::SLEEP,
                    178 => damage_type::STOP,
                    _ => return,
                };
                write_sub(raw, code, 100, 0, 0.0, 0.0, 0, 0, [0.0; 3], 0.0, 0);
                raw[0x5C..0x60].copy_from_slice(&60.0f32.to_le_bytes());
            });
            let mut w = combat_world(build_bdm(64, |_, _, _| {}), |_| {});
            let mut set = (**w.fighters[1].mob_action.bac()).clone();
            set.cmn_bdm = Some(bdm);
            w.fighters[1].set_bac(Arc::new(set));
            let effects = kinds.iter().map(|&kind| SoulEffect {
                kind,
                condition: if kind == NO_SLEEP {
                    condition::ALWAYS
                } else {
                    condition::BATTLE_TIME
                },
                times: 1,
                stacks: false,
                frames: (kind != NO_SLEEP).then_some(0.0),
                values: [if kind == NO_SLEEP { -1.0 } else { 0.1 }; 6],
                chance: None,
                amounts: [0.0; 6],
                target: target::OWN,
                start_vfx: None,
                lasting_vfx: None,
                icon: 0,
                bonus: StatBonus::ZERO,
                assist: 0.0,
            });
            let effects: Vec<_> = effects.collect();
            assert!(effects.iter().all(crate::super_soul::supports));
            w.fighters[1].set_super_soul(Arc::new(SuperSoul {
                id: 159,
                name: String::new(),
                effects,
            }));
            // It cannot be avoided.
            w.fighters[1].damage.invincible_frames = 100.0;
            let health = victim(&w).health;
            for _ in 0..20 {
                step(&mut w, 0);
            }
            assert_eq!(victim(&w).health, health, "no damage");
            assert_eq!(victim(&w).stats.last_attacker, None);
            victim(&w).state.id
        };
        assert_eq!(after(&[SLEEP]), MobStateId::SleepDamage);
        assert_eq!(after(&[FREEZE]), MobStateId::StopDamage);
        assert_eq!(after(&[FREEZE, NO_SLEEP]), MobStateId::StopDamage);
        assert!(after(&[SLEEP, NO_SLEEP]).is_idle());
    }

    #[test]
    fn each_kind_of_hit_has_its_state_and_action() {
        use MobStateId::*;
        for (code, state, action) in [
            (damage_type::BLIND, Taiyou, 0xb0),
            (damage_type::SHOCK, ShockDamage, 0xb3),
            (damage_type::SQUASH, SquashDown, 0xb4),
            (damage_type::SLEEP, SleepDamage, 0xb5),
            (damage_type::PARALYSIS, ParalysisDamage, 0xb7),
            (damage_type::REACTION, CmnReaction, 0xc0),
            (damage_type::LARGE_SHOT, LargeShotDamage, 0x126),
        ] {
            let mut w = world(code, 0, 0xc0 as f32, 0.0);
            hit(&mut w, HIT);
            assert_eq!(victim(&w).state.id, state);
            assert_eq!(victim(&w).cur_action(), action, "{state:?}");
            for _ in 0..1000 {
                step(&mut w, 0);
            }
            assert!(victim(&w).state.id.is_idle(), "{state:?} ends");
        }
    }

    #[test]
    fn paralysis_lasts_as_long_as_the_hit_says_and_starts_again() {
        let mut w = world(damage_type::PARALYSIS, 0, 100.0, 90.0);
        hit(&mut w, HIT);
        for _ in 0..60 {
            step(&mut w, 0);
        }
        hit(&mut w, HIT);
        assert_eq!(victim(&w).statuses.hold_frames, 100.0);
        let mut ticks = 0;
        while victim(&w).cur_action() == cmn::PARALYZED {
            step(&mut w, 0);
            ticks += 1;
        }
        assert_eq!(ticks, 101);

        // Without the mash value the second hit changes nothing.
        let mut w = world(damage_type::PARALYSIS, 0, 100.0, 0.0);
        hit(&mut w, HIT);
        for _ in 0..60 {
            step(&mut w, 0);
        }
        hit(&mut w, HIT);
        assert!(victim(&w).statuses.hold_frames < 45.0);
    }

    #[test]
    fn a_sleeper_wakes_up_once_the_time_after_falling_asleep_is_over() {
        let mut w = world(damage_type::SLEEP, 0, 30.0, 0.0);
        hit(&mut w, HIT);
        assert!(lasts(&mut w, 0) > ASLEEP_FRAME as u32 + 30);
    }

    #[test]
    fn a_stopped_fighter_stands_still_until_time_or_mashing_frees_it() {
        let mut w = world(damage_type::STOP, 0, 120.0, 4.1);
        // In the middle of a run, which stops where it is.
        for _ in 0..10 {
            w.step(&[
                PlayerInput::default(),
                PlayerInput {
                    stick_x: 127,
                    ..Default::default()
                },
            ]);
        }
        w.fighters[0].position = w.fighters[1].position + Vec3::Z * 1.31;
        hit(&mut w, HIT);
        let still = |w: &BattleWorld| {
            let f = victim(w);
            (f.position, f.cur_action(), f.mob_action.frame())
        };
        let before = still(&w);
        let mut mashing = w.clone();
        let mut hit_again = w.clone();
        for _ in 0..100 {
            step(&mut w, 0);
            assert_eq!(still(&w), before);
            assert!(w.fighters[1].mob_action.active_hitboxes().is_empty() || w.hits.is_empty());
        }
        assert_eq!(lasts(&mut w, 0), 20);

        // Two of seven for each press, in every other tick.
        assert_eq!(lasts(&mut mashing, buttons::LIGHT), 28);

        hit(&mut hit_again, NORMAL_HIT);
        assert_eq!(victim(&hit_again).state.id, MobStateId::Damage);
    }

    #[test]
    fn poison_takes_health_until_the_last_point() {
        let mut w = world(damage_type::NORMAL, status_flags::POISON, 0.0, 0.0);
        hit(&mut w, HIT);
        let f = &mut w.fighters[1];
        f.max_health = 60_000.0;
        f.health = 60_000.0;
        let poison = BdmSubEntry {
            status: status_flags::POISON,
            ..*w.fighters[0]
                .mob_action
                .bac()
                .chara_bdm
                .as_ref()
                .unwrap()
                .entries[HIT as usize]
                .sub_entries
                .first()
                .unwrap()
        };
        w.fighters[1].apply_hit_status(&poison, true);
        for _ in 0..80 {
            step(&mut w, 0);
        }
        // 1.25 per frame at 50000 health and more.
        assert!((victim(&w).health - (60_000.0 - 100.0)).abs() < 0.5);
        assert!(
            cmn::STUN_LOOP.contains(&victim(&w).cur_action()) || victim(&w).cur_action() == 0x44
        );

        w.fighters[1].health = 5.0;
        for _ in 0..300 {
            step(&mut w, 0);
        }
        let f = victim(&w);
        assert!(!f.stats.ko && f.health > 0.0 && f.health <= 1.0);
        assert!(!f.statuses.is_poisoned());
        assert_eq!(f.cur_action(), cmn::IDLE_GROUND);
    }

    /// Gives the second fighter a soul with this kind of effect.
    fn give_soul(w: &mut BattleWorld, kind: i32, frames: Option<f32>) {
        let effect = SoulEffect {
            kind,
            condition: match frames {
                None => condition::ALWAYS,
                Some(_) => condition::REINFORCEMENT,
            },
            times: -1,
            stacks: false,
            frames,
            values: [-1.0; 6],
            chance: None,
            amounts: [0.0; 6],
            target: target::OWN,
            start_vfx: None,
            lasting_vfx: None,
            icon: 0,
            bonus: StatBonus::ZERO,
            assist: 0.0,
        };
        assert!(crate::super_soul::supports(&effect));
        w.fighters[1].set_super_soul(Arc::new(SuperSoul {
            id: 58,
            name: String::new(),
            effects: vec![effect],
        }));
    }

    #[test]
    fn super_souls_keep_the_reactions_to_some_hits_away() {
        use damage_type::*;
        let all = [
            (effect_kind::NO_STATUSES, vec![SLEEP]),
            (effect_kind::NO_HOLDS, vec![BLIND, SHOCK, PARALYSIS, STOP]),
        ];
        for (kind, kept_away) in all {
            for code in [SLEEP, BLIND, SHOCK, PARALYSIS, STOP, TIME_STOP] {
                let mut w = world(code, 0, 30.0, 0.0);
                give_soul(&mut w, kind, None);
                step(&mut w, 0);
                let health = victim(&w).health;
                hit(&mut w, HIT);
                assert!(victim(&w).health < health);
                let state = victim(&w).state.id;
                let is_held = state.holds() || state == MobStateId::Taiyou;
                assert_eq!(is_held, !kept_away.contains(&code), "{code}");
            }
        }
    }

    #[test]
    fn super_souls_cure_and_keep_away_what_lasts() {
        let flags = status_flags::POISON | status_flags::SLOW | status_flags::STUN;
        let mut w = world(damage_type::NORMAL, flags, 100.0, 0.0);
        give_soul(&mut w, effect_kind::NO_STATUSES, Some(10.0));
        let is_ill = |w: &BattleWorld| {
            let s = victim(w).statuses;
            assert_eq!(s.is_poisoned(), s.is_slowed());
            s.is_poisoned()
        };
        hit(&mut w, HIT);
        assert!(is_ill(&w));
        w.fighters[1].soul_event(condition::REINFORCEMENT, None);
        step(&mut w, 0);
        assert!(!is_ill(&w) && victim(&w).statuses.is_immune_to_poison());
        w.fighters[1].poison();
        assert!(!victim(&w).statuses.is_poisoned());
        for _ in 0..12 {
            step(&mut w, 0);
        }
        w.fighters[1].poison();
        assert!(victim(&w).statuses.is_poisoned());
    }

    #[test]
    fn a_soul_can_take_the_guard_away() {
        let guards = |kind| {
            let mut w = world(damage_type::NORMAL, 0, 0.0, 0.0);
            give_soul(&mut w, kind, None);
            for _ in 0..5 {
                step(&mut w, buttons::GUARD);
            }
            victim(&w).state.id == MobStateId::Guard
        };
        assert!(guards(effect_kind::NO_SKILLS));
        assert!(!guards(effect_kind::NO_GUARD));
    }

    #[test]
    fn forbidden_skills_wait_for_the_end_of_the_one_that_plays() {
        let mut w = world(damage_type::NORMAL, 0, 0.0, 0.0);
        give_soul(&mut w, effect_kind::NO_SKILLS, Some(1.0));
        let forbidden_after = |w: &mut BattleWorld, state, active: bool| {
            if active {
                w.fighters[1].soul_event(condition::REINFORCEMENT, None);
            } else {
                w.fighters[1].super_soul = None;
            }
            w.fighters[1].state.id = state;
            w.fighters[1].update_limits();
            let s = victim(w).statuses;
            [0, 4, 6, 7, 8].map(|slot| s.forbids(forbidden::skill(slot)))
        };
        let all = [true, true, true, false, true];
        assert_eq!(forbidden_after(&mut w, MobStateId::Skill, true), [false; 5]);
        assert_eq!(forbidden_after(&mut w, MobStateId::Fw, true), all);
        let only_awoken = [false, false, false, false, true];
        assert_eq!(
            forbidden_after(&mut w, MobStateId::Skill, false),
            only_awoken
        );
        assert_eq!(forbidden_after(&mut w, MobStateId::Fw, false), [false; 5]);
    }

    #[test]
    fn a_slowed_fighter_loses_a_fifth_of_its_speeds() {
        let mut w = world(damage_type::NORMAL, status_flags::SLOW, 0.0, 0.0);
        let f = &mut w.fighters[1];
        f.stats.ground_speed = 1.5;
        f.stats.boost_speed = 2.0;
        hit(&mut w, HIT);
        let f = &mut w.fighters[1];
        assert!(f.statuses.is_slowed());
        f.state.id = MobStateId::Run;
        assert!((f.move_speed() - 1.2).abs() < 1e-5);
        f.state.id = MobStateId::BoostDash;
        assert!((f.move_speed() - 1.6).abs() < 1e-5);
        // Attacks are as fast as ever.
        f.state.id = MobStateId::Skill;
        assert_eq!(f.move_speed(), 1.0);
    }

    #[test]
    fn candy_cannot_be_hit_or_attack_and_ends_lying_down() {
        let mut w = world(damage_type::NORMAL, status_flags::CANDY, 0.0, 0.0);
        hit(&mut w, HIT);
        assert!(victim(&w).statuses.is_candy());
        let health = victim(&w).health;
        for tick in 0..299 {
            if tick % 50 == 0 {
                w.fighters[0].enter_skill(NORMAL_HIT, &Default::default());
            }
            let mashes = tick % 2 == 0 && tick < 280;
            step(&mut w, if mashes { buttons::LIGHT } else { 0 });
            assert_ne!(victim(&w).state.id, MobStateId::Skill);
        }
        assert_eq!(victim(&w).health, health);
        step(&mut w, 0);
        step(&mut w, 0);
        assert!(!victim(&w).statuses.is_candy());
        assert_eq!(victim(&w).state.id, MobStateId::Down);
    }

    #[test]
    fn an_action_lifts_the_seal_of_its_target() {
        let mut w = world(damage_type::NORMAL, status_flags::SEAL, 0.0, 0.0);
        hit(&mut w, HIT);
        assert!(victim(&w).statuses.is_sealed());
        step(&mut w, 0);
        assert!(w.fighters[0].target_sealed);
        w.fighters[0].lifts_seal = true;
        step(&mut w, 0);
        assert!(!victim(&w).statuses.is_sealed());
        assert!(!w.fighters[0].lifts_seal);
        step(&mut w, 0);
        assert!(!w.fighters[0].target_sealed);
    }

    #[test]
    fn a_seal_ends_after_its_time() {
        for (time, sealed) in [(100.0, false), (0.0, true)] {
            let mut w = world(damage_type::NORMAL, status_flags::SEAL, time, 0.0);
            hit(&mut w, HIT);
            for _ in 0..99 {
                step(&mut w, 0);
                assert!(victim(&w).statuses.is_sealed());
            }
            step(&mut w, 0);
            assert_eq!(victim(&w).statuses.is_sealed(), sealed);
        }
    }

    #[test]
    fn status_effects_roll_back() {
        let codes = [0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x1f, 0x03, 0x18];
        let bdm = build_bdm(64, |id, _, raw| {
            let code = codes[id % codes.len()];
            write_sub(raw, code, 10, 0, 0.0, 0.0, 0, 0, [0.0; 3], 0.0, 0);
            let status = [0, 0x1, 0x2_0000, 0x4_0000, 0x10_0000][id % 5] as u32;
            raw[0x54..0x58].copy_from_slice(&status.to_le_bytes());
            raw[0x5C..0x60].copy_from_slice(&40f32.to_le_bytes());
            raw[0x60..0x64].copy_from_slice(&3f32.to_le_bytes());
        });
        let mut w = combat_world(bdm, |_| {});
        for f in &mut w.fighters {
            f.health = 100_000.0;
            f.max_health = 100_000.0;
        }
        let mut inputs = ScriptedInputs::new(7, 2);
        let mut test = SyncTest::new(w, 8);
        for _ in 0..900 {
            if let Err(desync) = test.advance(&inputs.next_tick()) {
                panic!("{desync}");
            }
        }
    }
}
