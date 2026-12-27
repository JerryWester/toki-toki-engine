//! Looking through the scouter: when it opens and closes, and what the
//! fighter cannot do meanwhile.
//!
//! The rules are read from `DBXV2.exe`, because the decomp lacks the function
//! at 0x1401ec4e0 that runs them. It calls `Mob::Func0D7030` to open the
//! scouter and `Mob::Func0D6F70` to close it. The first-person view is
//! [`crate::camera_system::CameraIndex::Scouter`], and the renderer draws the
//! readings.
//!
//! Not ported: the game keeps it closed during cut-ins, recorded cameras and
//! the parts of a battle that the engine does not have.

use crate::checksum::{Checksum, StateHasher};
use crate::mob_state::MobStateId;

/// Ticks before it can be closed with the button: 0.25 seconds (0x1401e0b40).
const SHORTEST: u32 = 15;

/// `Mob +0x78` while it is open: no attacks and skills (`0x20`), no boost
/// dash (`0x8000`).
pub(crate) const FLAGS_78: u32 = 0x8020;

/// The scouter of one fighter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scouter {
    /// Ticks since it was opened, while it is open (`Mob +0x2304`).
    open: Option<u32>,
    /// The button was down on the last tick.
    was_held: bool,
}

impl Scouter {
    pub fn is_open(self) -> bool {
        self.open.is_some()
    }

    /// One tick, with the state the fighter is in at its end.
    pub(crate) fn update(&mut self, held: bool, state: MobStateId) {
        let was_held = std::mem::replace(&mut self.was_held, held);
        let pressed = held && !was_held;
        self.open = match self.open {
            _ if !allows(state) => None,
            Some(ticks) if pressed && ticks >= SHORTEST => None,
            Some(ticks) => Some(ticks.saturating_add(1)),
            None => pressed.then_some(0),
        };
    }
}

/// The states in the table at 0x1401ec9a4: standing, moving and jumping. It
/// also has 0x3b, which the sim lacks.
fn allows(state: MobStateId) -> bool {
    use MobStateId::*;
    matches!(state, Fw | Run | Jump | Rise | Fall | ShootingFw)
}

impl Checksum for Scouter {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { open, was_held } = self;
        open.checksum(h);
        was_held.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::pad;
    use crate::{BattleWorld, PlayerInput};

    fn run(w: &mut BattleWorld, buttons: u32, ticks: usize) -> bool {
        let input = PlayerInput {
            buttons,
            ..PlayerInput::default()
        };
        for _ in 0..ticks {
            w.step(&[input, PlayerInput::default()]);
        }
        w.fighters[0].scouter.is_open()
    }

    #[test]
    fn the_button_opens_and_closes_it() {
        let mut w = BattleWorld::new_training_arena();
        assert!(!run(&mut w, 0, 5));
        // Holding the button is one press.
        assert!(run(&mut w, pad::DPAD_LEFT, 60));
        assert!(run(&mut w, 0, 5));
        assert!(!run(&mut w, pad::DPAD_LEFT, 1));
        assert!(!w.fighters[1].scouter.is_open());
    }

    #[test]
    fn it_stays_open_for_a_quarter_of_a_second() {
        let mut w = BattleWorld::new_training_arena();
        run(&mut w, pad::DPAD_LEFT, 1);
        run(&mut w, 0, 10);
        assert!(run(&mut w, pad::DPAD_LEFT, 1));
        run(&mut w, 0, 10);
        assert!(!run(&mut w, pad::DPAD_LEFT, 1));
    }

    #[test]
    fn guarding_closes_it_and_attacks_do_not_start() {
        let mut w = BattleWorld::new_training_arena();
        run(&mut w, 0, 5);
        assert!(run(&mut w, pad::DPAD_LEFT, 1));
        assert!(run(&mut w, pad::WEST, 5));
        assert!(w.fighters[0].state.id.is_idle());
        assert!(!run(&mut w, pad::RB, 5));
        assert_eq!(w.fighters[0].state.id, MobStateId::Guard);
    }

    /// Jerry, from the game: only blocking closes it, and the button itself.
    #[test]
    fn no_other_button_closes_it() {
        let buttons = [
            pad::NORTH,
            pad::WEST,
            pad::SOUTH,
            pad::EAST,
            pad::LB,
            pad::LT,
            pad::RT,
            pad::LT | pad::RT,
            pad::RT | pad::WEST,
            pad::LT | pad::RT | pad::NORTH,
        ];
        for button in buttons {
            for stick in [0, 127] {
                let mut w = BattleWorld::new_training_arena();
                run(&mut w, 0, 5);
                assert!(run(&mut w, pad::DPAD_LEFT, 1));
                for held in [button, 0, button, 0] {
                    let input = PlayerInput {
                        buttons: held,
                        stick_y: stick,
                        ..PlayerInput::default()
                    };
                    for _ in 0..30 {
                        w.step(&[input, PlayerInput::default()]);
                        let f = &w.fighters[0];
                        let state = f.state.id;
                        assert!(f.scouter.is_open(), "{button:#x} {stick} {state:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn being_hit_closes_it() {
        let mut s = Scouter::default();
        s.update(true, MobStateId::Fw);
        assert!(s.is_open());
        s.update(true, MobStateId::Damage);
        assert!(!s.is_open());
        // The button has to be pressed again.
        s.update(true, MobStateId::Fw);
        assert!(!s.is_open());
    }
}
