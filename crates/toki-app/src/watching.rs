//! Whom the camera follows while the player's own fighter is out.

use toki_sim::BattleWorld;
use toki_sim::input::buttons;

/// The choice of the player at this machine. Only the camera follows it, so
/// that nobody else has to know.
#[derive(Debug, Clone, Default)]
pub struct Watching {
    /// None for the player's own fighter.
    subject: Option<usize>,
    /// The buttons that were down before.
    held: u32,
}

impl Watching {
    /// Whom the camera follows, for the player of the fighter `me`.
    pub fn subject(&self, me: usize) -> usize {
        self.subject.unwrap_or(me)
    }

    /// Follows the buttons of the fighter `me` in the last tick
    /// (`MainSystem::JobCamera`).
    pub fn update(&mut self, world: &BattleWorld, me: usize) {
        let Some(own) = world.fighters.get(me) else {
            self.subject = None;
            return;
        };
        let held = own.command.pad_output().buttons;
        let pressed = held & !std::mem::replace(&mut self.held, held);
        if !world.is_out(me) {
            self.subject = None;
        } else if !own.is_down() {
            // It still flies.
        } else if pressed & buttons::HEAVY != 0 {
            self.subject = next(world, me, self.subject(me), true);
        } else if pressed & buttons::LIGHT != 0 {
            self.subject = next(world, me, self.subject(me), false);
        } else if pressed & buttons::JUMP != 0 {
            self.subject = None;
        }
    }
}

/// The ally after `now`, or before it (`MainSystemNextSubject::Select`,
/// 0x140152ad0). Those that are out count too.
fn next(world: &BattleWorld, me: usize, now: usize, is_forward: bool) -> Option<usize> {
    let count = world.fighters.len();
    let step = if is_forward { 1 } else { count - 1 };
    (1..=count)
        .map(|i| (now + i * step) % count)
        .find(|&i| i != me && world.is_ally(me, i))
}

#[cfg(test)]
mod tests {
    use toki_sim::{PlayerInput, Team};

    use super::*;

    #[test]
    fn whoever_is_out_goes_through_the_allies() {
        use Team::{Alpha, Beta};
        let mut world = BattleWorld::new_battle(&[Alpha, Alpha, Alpha, Beta, Beta, Beta]);
        let mut watching = Watching::default();
        let layout = std::sync::Arc::new(toki_sim::PadLayout::passthrough());
        world.fighters[1].command.set_pad_layout(layout);
        let mut press = |world: &mut BattleWorld, buttons| {
            for buttons in [buttons, 0] {
                let mut inputs = [PlayerInput::default(); 6];
                inputs[1].buttons = buttons;
                world.step(&inputs);
                watching.update(world, 1);
            }
            watching.subject(1)
        };
        assert_eq!(press(&mut world, buttons::HEAVY), 1, "still standing");
        world.fighters[1].knock_out();
        assert_eq!(press(&mut world, buttons::HEAVY), 2);
        assert_eq!(press(&mut world, buttons::HEAVY), 0, "past the enemies");
        assert_eq!(press(&mut world, buttons::LIGHT), 2);
        assert_eq!(press(&mut world, buttons::JUMP), 1, "itself");
        assert_eq!(press(&mut world, buttons::LIGHT), 0);
        world.fighters[1].stats.revival = world.fighters[1].stats.revive_energy;
        assert_eq!(press(&mut world, 0), 1, "helped up");
    }
}
