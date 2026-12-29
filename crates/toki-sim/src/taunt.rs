//! Forcing enemies to target a fighter, as the skills "Taunt" and "The Savior
//! Has Come" and some Super Souls do (`Mob::UpdateLockers`, 0x1400e8220).

use crate::BattleWorld;
use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;

/// Who a fighter wants to be the target of (`Mob +0x2200`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Taunt {
    /// All enemies, or only the one that the fighter is locked on to.
    pub everyone: bool,
    /// For this long, from the tick that an enemy notices.
    pub frames: f32,
    /// Over as soon as the time is for one enemy. A skill ends its own.
    pub once: bool,
}

/// What a fighter does about the taunts of its enemies.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Taunts {
    pub own: Option<Taunt>,
    /// The enemies that taunt it, and the frames left of each.
    noticed: Vec<(usize, f32)>,
    /// The one that it has to target.
    by: Option<usize>,
}

impl Taunts {
    fn forget(&mut self, enemy: usize) {
        self.noticed.retain(|(who, _)| *who != enemy);
    }
}

impl Fighter {
    /// The move that taunts is over, or a hit has cut it short: nobody new
    /// notices. That the latter counts too is assumed.
    pub(crate) fn end_taunt_move(&mut self) {
        self.taunts.own = self.taunts.own.filter(|t| t.once);
    }

    /// It has to target the enemy that taunts it, and cannot choose another.
    pub fn is_taunted(&self) -> bool {
        self.taunts.by.is_some()
    }
}

impl BattleWorld {
    pub(crate) fn update_taunts(&mut self) {
        for me in 0..self.fighters.len() {
            self.notice_taunts(me);
            self.count_down_taunts(me);
        }
    }

    /// `MobLockerSearch::Find` (0x1400c0510): of several, the nearest wins.
    /// Left out: during a throw, only its partner's taunt counts.
    fn notice_taunts(&mut self, me: usize) {
        let mut nearest: Option<(usize, f32)> = None;
        for enemy in 0..self.fighters.len() {
            let (mine, other) = (&self.fighters[me], &self.fighters[enemy]);
            let Some(taunt) = other.taunts.own else {
                continue;
            };
            let is_meant = taunt.everyone || other.lock_on == Some(me);
            if !is_meant || other.team == mine.team || other.stats.ko {
                continue;
            }
            let distance = other.position.distance_squared(mine.position);
            if nearest.is_none_or(|(_, least)| distance < least) {
                nearest = Some((enemy, distance));
            }
            let noticed = &mut self.fighters[me].taunts.noticed;
            if noticed.iter().all(|(who, _)| *who != enemy) {
                noticed.push((enemy, taunt.frames));
            }
        }
        let fighter = &mut self.fighters[me];
        if let (Some((enemy, _)), None) = (nearest, fighter.taunts.by) {
            fighter.taunts.by = Some(enemy);
            fighter.lock_on = Some(enemy);
        }
    }

    fn count_down_taunts(&mut self, me: usize) {
        let mut noticed = std::mem::take(&mut self.fighters[me].taunts.noticed);
        noticed.retain_mut(|(enemy, left)| {
            *left -= 1.0;
            let taunter = &mut self.fighters[*enemy];
            let is_over = *left < 0.0;
            if taunter.stats.ko || is_over && taunter.taunts.own.is_some_and(|t| t.once) {
                taunter.taunts.own = None;
            }
            !is_over && !taunter.stats.ko
        });
        let fighter = &mut self.fighters[me];
        fighter.taunts.noticed = noticed;
        let Some(by) = fighter.taunts.by else {
            return;
        };
        if fighter.taunts.noticed.iter().all(|(who, _)| *who != by) {
            fighter.taunts.by = None;
        } else if fighter.lock_on.is_none() {
            // A hit that costs it the target ends the taunt too.
            fighter.taunts.by = None;
            fighter.taunts.forget(by);
            self.fighters[by].taunts.own = None;
        }
    }
}

impl Checksum for Taunts {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { own, noticed, by } = self;
        if let Some(taunt) = own {
            let Taunt {
                everyone,
                frames,
                once,
            } = taunt;
            everyone.checksum(h);
            frames.checksum(h);
            once.checksum(h);
        }
        for (enemy, left) in noticed {
            enemy.checksum(h);
            left.checksum(h);
        }
        by.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlayerInput, pad_buttons};

    /// The first fighter, and two enemies that aim at nobody.
    fn world(everyone: bool, frames: f32, once: bool) -> BattleWorld {
        let mut w = BattleWorld::new_training_arena();
        w.fighters.push(w.fighters[1].clone());
        for f in &mut w.fighters[1..] {
            (f.lock_on, f.is_played) = (None, true);
        }
        w.step(&[]);
        w.fighters[0].taunts.own = Some(Taunt {
            everyone,
            frames,
            once,
        });
        w
    }

    fn targets(w: &BattleWorld) -> [Option<usize>; 2] {
        [1, 2].map(|i| w.fighters[i].lock_on)
    }

    #[test]
    fn a_taunt_reaches_everyone_or_the_target() {
        let mut w = world(true, 10.0, true);
        w.step(&[]);
        assert_eq!(targets(&w), [Some(0); 2]);
        let mut w = world(false, 10.0, false);
        w.step(&[]);
        assert_eq!(targets(&w), [Some(0), None]);
    }

    #[test]
    fn the_lock_on_button_does_nothing_until_it_is_over() {
        let mut w = world(true, 10.0, true);
        let press = PlayerInput {
            buttons: pad_buttons::RB,
            ..Default::default()
        };
        let mut tap = || {
            w.step(&[PlayerInput::default(), press]);
            w.step(&[]);
            w.fighters[1].lock_on
        };
        for _ in 0..5 {
            assert_eq!(tap(), Some(0));
        }
        assert_eq!(tap(), None);
        assert_eq!(w.fighters[0].taunts.own, None);
    }

    #[test]
    fn a_lost_target_or_a_knockout_ends_it() {
        let mut w = world(true, 100.0, true);
        w.step(&[]);
        w.fighters[1].lock_on = None;
        w.step(&[]);
        assert!(!w.fighters[1].is_taunted());
        assert!(w.fighters[2].is_taunted());
        w.fighters[0].stats.ko = true;
        w.step(&[]);
        assert!(!w.fighters[2].is_taunted());
    }

    #[test]
    fn the_nearest_taunt_wins() {
        let mut w = world(true, 100.0, true);
        let mut near = w.fighters[0].clone();
        near.position = w.fighters[1].position.lerp(near.position, 0.5);
        w.fighters.push(near);
        w.step(&[]);
        assert_eq!(targets(&w), [Some(3); 2]);
    }
}
