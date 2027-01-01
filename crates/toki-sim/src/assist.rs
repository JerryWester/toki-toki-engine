//! Being knocked out while the allies still fight: what a fighter loses then,
//! and what it can still do for an ally that it aims at.

use toki_formats::chara_stats::Assist;

use crate::checksum::{Checksum, StateHasher};
use crate::input::buttons;
use crate::mob_stats::MobStats;
use crate::{BattleWorld, FIXED_DT, Fighter};

/// How long one press of the button lasts (0x141487b30).
const PRESS_SECONDS: f32 = 0.2;

/// Whom a fighter that is out assists, until the press is over
/// (`Mob +0x2338`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Assisting {
    target: usize,
    seconds: f32,
}

/// What the assists of allies do to a fighter in this tick
/// (`Mob +0x2348` to `+0x2350`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Assisted {
    /// Scales the damage it takes.
    pub defence: f32,
    /// Scales the damage it does.
    pub attack: f32,
    /// Scales how fast it moves.
    pub speed: f32,
}

impl Default for Assisted {
    fn default() -> Self {
        Self {
            defence: 1.0,
            attack: 1.0,
            speed: 1.0,
        }
    }
}

impl Fighter {
    /// Who gets something from it now, and what.
    pub fn assists(&self) -> Option<(usize, Assist)> {
        Some((self.assisting?.target, self.stats.assist?))
    }

    /// `Mob::vf61` (0x1400c4f30): what a fighter loses at the blow that knocks
    /// it out.
    pub(crate) fn lose_all(&mut self) {
        self.revert_form();
        self.ki = 0.0;
        self.lock_on = None;
    }

    fn take_assist(&mut self, assist: Assist) {
        match assist {
            Assist::Ki(amount) => MobStats::add_ki(&mut self.ki, self.max_ki, amount),
            Assist::Stamina(amount) => {
                self.stamina = (self.stamina + amount).min(self.max_stamina);
            }
            Assist::Health(amount) => {
                self.stats.heal(&mut self.health, self.max_health, amount);
            }
            Assist::Defence(scale) => self.assisted.defence = scale,
            Assist::Attack(scale) => self.assisted.attack = scale,
            Assist::Speed(scale) => self.assisted.speed = scale,
        }
    }
}

impl BattleWorld {
    /// Whether the fighter `me` is out while its team fights on. It can assist
    /// and watch its allies then (`Mob::vf62`).
    pub fn is_out(&self, me: usize) -> bool {
        self.fighters[me].needs_help()
            && self.is_fighting()
            && (0..self.fighters.len()).any(|i| i != me && self.is_ally(me, i))
    }

    /// Takes from whoever was knocked out in this tick what it loses.
    /// `was_ko` is who was out before it. In training, where fighters get up by
    /// themselves, they keep it.
    pub(crate) fn drop_the_fallen(&mut self, was_ko: &[bool]) {
        for (fighter, was_ko) in self.fighters.iter_mut().zip(was_ko) {
            if fighter.stats.ko && !was_ko && !fighter.perks.gets_up {
                fighter.lose_all();
            }
        }
    }

    /// Lets the fighters that are out assist an ally for as long as they hold
    /// the ki blast button (0x1400ebad0).
    pub(crate) fn update_assists(&mut self) {
        for fighter in &mut self.fighters {
            fighter.assisted = Assisted::default();
        }
        for me in 0..self.fighters.len() {
            let own = &self.fighters[me];
            if !self.is_out(me) {
                self.fighters[me].assisting = None;
                continue;
            }
            if let Some((target, assist)) = own.assists() {
                self.fighters[target].take_assist(assist);
            } else if own.command.is_held(buttons::KIBLAST)
                && let Some(target) = self.lock_target_of(me)
            {
                self.fighters[me].assisting = Some(Assisting {
                    target,
                    seconds: PRESS_SECONDS,
                });
            }
            let assisting = &mut self.fighters[me].assisting;
            if let Some(now) = assisting {
                now.seconds -= FIXED_DT;
                if now.seconds <= 0.0 {
                    *assisting = None;
                }
            }
        }
    }
}

impl Checksum for Assisting {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { target, seconds } = *self;
        target.checksum(h);
        seconds.checksum(h);
    }
}

impl Checksum for Assisted {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            defence,
            attack,
            speed,
        } = *self;
        defence.checksum(h);
        attack.checksum(h);
        speed.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Vec3;

    use super::*;
    use crate::{PadLayout, PlayerInput, Team};

    /// 0 is out and has the ally 1 beside it; 2 and 3 are far away.
    fn one_is_out(assist: Assist) -> BattleWorld {
        let teams = [Team::Alpha, Team::Alpha, Team::Beta, Team::Beta];
        let mut world = BattleWorld::new_battle(&teams);
        world.arena_radius = 1000.0;
        for (i, fighter) in world.fighters.iter_mut().enumerate() {
            let far = if i < 2 { 0.0 } else { 40.0 };
            fighter.position = Vec3::new(3.0 * i as f32, fighter.position.y, far);
            let layout = PadLayout::passthrough();
            fighter.command.set_pad_layout(Arc::new(layout));
            fighter.is_played = true;
        }
        world.fighters[0].stats.assist = Some(assist);
        world.fighters[0].lock_on = Some(2);
        world.fighters[0].knock_out();
        world
    }

    fn hold(world: &mut BattleWorld, buttons: u32, ticks: usize) {
        for _ in 0..ticks {
            let mut inputs = [PlayerInput::default(); 4];
            inputs[0].buttons = buttons;
            world.step(&inputs);
        }
    }

    #[test]
    fn a_blow_that_knocks_out_takes_everything() {
        let mut world = one_is_out(Assist::Ki(1.0));
        let was_ko = [true, false, false, false];
        for i in [1, 2] {
            let f = &mut world.fighters[i];
            (f.ki, f.lock_on, f.stats.ko) = (100.0, Some(3 - i), true);
        }
        // In training it gets up by itself.
        world.fighters[2].perks.gets_up = true;
        world.drop_the_fallen(&was_ko);
        let left = |i: usize| (world.fighters[i].ki, world.fighters[i].lock_on);
        assert_eq!(left(1), (0.0, None));
        assert_eq!(left(2), (100.0, Some(1)));
        assert!(world.is_out(1) && !world.is_out(2) && !world.is_out(3));
    }

    #[test]
    fn an_assist_needs_a_target_and_lasts_while_the_button_is_down() {
        let mut world = one_is_out(Assist::Ki(1.0));
        world.fighters[1].ki = 0.0;
        assert_eq!(world.fighters[0].lock_on, None, "lost with the knockout");
        hold(&mut world, buttons::KIBLAST, 10);
        assert_eq!(world.fighters[1].ki, 0.0, "nobody to assist");

        hold(&mut world, 0, 1);
        hold(&mut world, buttons::LOCK_ON, 1);
        hold(&mut world, 0, 1);
        assert_eq!(world.fighters[0].lock_on, Some(1));
        assert_eq!(world.fighters[0].assists(), None);
        hold(&mut world, buttons::KIBLAST, 120);
        let got = world.fighters[1].ki;
        // The frame that notices the button gives nothing yet.
        assert!((105.0..120.0).contains(&got), "{got}");
        assert_eq!(world.fighters[0].assists(), Some((1, Assist::Ki(1.0))));
        hold(&mut world, 0, 20);
        let got = world.fighters[1].ki;
        hold(&mut world, 0, 20);
        assert_eq!(world.fighters[1].ki, got);
        assert_eq!(world.fighters[0].assists(), None);
    }

    #[test]
    fn some_assists_only_work_for_as_long_as_they_go_on() {
        let assisted = |assist| {
            let mut world = one_is_out(assist);
            world.fighters[0].lock_on = Some(1);
            hold(&mut world, buttons::KIBLAST, 5);
            let now = world.fighters[1].assisted;
            let blow = world.fighters[1].blow_attack(-1);
            // Back on its feet, it no longer assists.
            let stats = &mut world.fighters[0].stats;
            stats.revival = stats.revive_energy;
            hold(&mut world, buttons::KIBLAST, 5);
            assert!(!world.is_out(0));
            assert_eq!(world.fighters[1].assisted, Assisted::default());
            (now, blow / world.fighters[1].blow_attack(-1))
        };
        let none = Assisted::default();
        let (now, blow) = assisted(Assist::Attack(1.5));
        assert_eq!(
            now,
            Assisted {
                attack: 1.5,
                ..none
            }
        );
        assert!((blow - 1.5).abs() < 1e-4);
        let (now, _) = assisted(Assist::Defence(0.5));
        assert_eq!(
            now,
            Assisted {
                defence: 0.5,
                ..none
            }
        );
        let (now, _) = assisted(Assist::Speed(1.4));
        assert_eq!(now, Assisted { speed: 1.4, ..none });
    }

    #[test]
    fn marks_of_a_beating_come_with_low_health_and_go_with_recovery() {
        let mut world = one_is_out(Assist::Ki(1.0));
        let fighter = &mut world.fighters[1];
        let mut marks_at = |share: f32| {
            fighter.health = fighter.max_health * share;
            fighter.battle_damage()
        };
        assert_eq!(marks_at(0.51), [false, false]);
        assert_eq!(marks_at(0.5), [true, false]);
        assert_eq!(marks_at(0.29), [true, true]);
        assert_eq!(marks_at(0.4), [true, false]);
        assert_eq!(marks_at(1.0), [false, false]);
    }

    #[test]
    fn health_and_stamina_go_no_higher_than_full() {
        for assist in [Assist::Health(5.0), Assist::Stamina(5.0)] {
            let mut world = one_is_out(assist);
            world.fighters[0].lock_on = Some(1);
            let ally = &mut world.fighters[1];
            (ally.health, ally.stamina) = (ally.max_health - 20.0, ally.max_stamina - 20.0);
            let before = (ally.health, ally.stamina);
            hold(&mut world, buttons::KIBLAST, 3);
            let ally = &world.fighters[1];
            assert_ne!((ally.health, ally.stamina), before);
            hold(&mut world, buttons::KIBLAST, 60);
            let ally = &world.fighters[1];
            if matches!(assist, Assist::Health(_)) {
                assert_eq!(ally.health, ally.max_health);
            }
            assert!(ally.stamina <= ally.max_stamina);
        }
    }
}
