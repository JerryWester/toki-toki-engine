//! Status effects: the blinding of a Solar Flare, sleep, electric shocks,
//! paralysis and time stops, which are states of their own that a hit puts its
//! victim in (`MobShareStateTaiyou` and its neighbours), and those that go on
//! whatever the fighter does: poison, slowness, a sealed awoken skill and being
//! turned into candy (`MobBadStatus`).
//!
//! Left out: the immunities, which only Super Souls and some characters of
//! missions have, and the states of missions (hypnosis, catching the attack of
//! a giant).

use glam::Vec3;
use toki_formats::bdm::BdmSubEntry;

use crate::TICK_RATE_HZ;
use crate::checksum::{Checksum, StateHasher};
use crate::damage::calc_throw_velocity;
use crate::fighter::Fighter;
use crate::mob_state::{MobStateId, cmn, pick};

/// `BdmSubEntry::status` bits.
pub mod status_flags {
    pub const CANDY: u32 = 0x1;
    pub const STUN: u32 = 0x1_0000;
    pub const POISON: u32 = 0x2_0000;
    pub const SLOW: u32 = 0x4_0000;
    /// The awoken skill cannot be used.
    pub const SEAL: u32 = 0x10_0000;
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
        if has(status_flags::CANDY) && can_be_candy {
            self.statuses.candy = Some(setting.candy_seconds * TICK_RATE_HZ);
        }
        if has(status_flags::STUN) {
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

    pub(crate) fn poison(&mut self) {
        let health = self.max_health.min(POISON_MAX_HEALTH);
        self.statuses.poison = Some(health * self.stats.break_setting.poison / 6000.0);
    }

    pub(crate) fn slow_down(&mut self) {
        self.statuses.slow = Some(self.stats.break_setting.slow);
    }

    /// `MobBadStatus::Update`, once per tick, also in hitstop.
    pub(crate) fn tick_statuses(&mut self) {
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
                self.stats
                    .apply_damage_without_ko(&mut self.health, damage, false);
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
        } = self;
        for value in [candy, stun, poison, slow, seal, mash] {
            value.checksum(h);
        }
        hold_frames.checksum(h);
        paralysis_extra.checksum(h);
        waking.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::bdm::damage_type;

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
        w.fighters[0].position = w.fighters[1].position + Vec3::Z * 1.1;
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
