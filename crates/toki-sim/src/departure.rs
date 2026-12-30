//! What becomes of the fighter of a player who leaves an online battle.
//!
//! The session says in the player's input that they are gone, so it happens at
//! the same tick on every machine, can be rolled back, and is in the recording.

use crate::{AiChoice, BattleWorld, Fighter, MobStateId, PlayerInput};

/// The bits of [`PlayerInput::buttons`] for it, above the pick.
const CPU: u32 = 1 << 28;
const REMOVE: u32 = 1 << 29;

/// What the host of the room set for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Departure {
    /// The fighter disappears, and counts as knocked out for good.
    #[default]
    Remove,
    /// The computer plays on with it.
    Cpu,
}

impl PlayerInput {
    /// What stands in for the input of a player who is gone.
    pub fn departed(departure: Departure) -> Self {
        Self {
            buttons: match departure {
                Departure::Remove => REMOVE,
                Departure::Cpu => CPU,
            },
            ..Self::default()
        }
    }

    pub fn departure(&self) -> Option<Departure> {
        match self.buttons {
            b if b & REMOVE != 0 => Some(Departure::Remove),
            b if b & CPU != 0 => Some(Departure::Cpu),
            _ => None,
        }
    }
}

impl Fighter {
    /// Takes it out of the battle. It stays in the list, so that everybody
    /// keeps their place in it.
    fn remove(&mut self) {
        self.is_removed = true;
        // It would get it back up.
        self.super_soul = None;
        self.perks.gets_up = false;
        self.stats.revival = 0.0;
        self.chara_collision = false;
        self.knock_out();
        self.change_state(MobStateId::Dead);
    }
}

impl BattleWorld {
    /// Takes note of who left. Once the fight is decided, it is too late to
    /// matter.
    pub(crate) fn note_departures(&mut self, inputs: &[PlayerInput]) {
        if self.is_decided() {
            return;
        }
        for (index, input) in inputs.iter().enumerate().take(self.fighters.len()) {
            let fighter = &self.fighters[index];
            let Some(departure) = input.departure().filter(|_| !fighter.is_removed) else {
                continue;
            };
            match departure {
                // Nobody would play it without the files.
                Departure::Cpu if fighter.ai_data.is_some() => {
                    if fighter.ai.is_none() {
                        self.set_ai(index, Some(AiChoice::Mode(0)));
                    }
                }
                _ => self.fighters[index].remove(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Team;
    use crate::demo::{Ending, Step};

    fn world(teams: &[Team]) -> BattleWorld {
        let mut world = BattleWorld::new_battle(teams);
        world.arena_radius = 1000.0;
        world
    }

    #[test]
    fn it_travels_in_the_input() {
        for departure in [Departure::Remove, Departure::Cpu] {
            let input = PlayerInput::departed(departure);
            let sent = PlayerInput::from_bytes(input.to_bytes());
            assert_eq!((sent.departure(), sent.pick()), (Some(departure), None));
        }
        let picked = PlayerInput::default().with_pick(Some(14));
        assert_eq!(picked.departure(), None);
    }

    #[test]
    fn the_others_fight_on_without_a_removed_fighter() {
        use Team::{Alpha, Beta};
        let mut world = world(&[Alpha, Alpha, Beta, Beta]);
        world.fighters[0].position = world.fighters[3].position;
        world.fighters[2].lock_on = Some(1);
        let mut inputs = [PlayerInput::default(); 4];
        inputs[1] = PlayerInput::departed(Departure::Remove);
        world.begin_demo(Ending::Online);
        for _ in 0..600 {
            world.step(&inputs);
        }
        assert_eq!(world.demo.as_ref().unwrap().step(), Step::Fight);
        assert!(world.fighters[1].is_removed && world.fighters[1].stats.ko);
        assert!((0..4).all(|i| !world.targets_of(i).contains(&1)));
        assert_ne!(world.fighters[2].lock_on, Some(1));
        assert!(!world.fighters[1].needs_help());
        // With the last one of a team, the fight is over.
        inputs[0] = inputs[1];
        for _ in 0..600 {
            world.step(&inputs);
        }
        assert!(world.is_over());
    }

    #[test]
    fn without_the_files_for_it_no_computer_takes_over() {
        let mut world = world(&[Team::Alpha, Team::Beta]);
        world.step(&[PlayerInput::departed(Departure::Cpu)]);
        assert!(world.fighters[0].is_removed);
    }
}
