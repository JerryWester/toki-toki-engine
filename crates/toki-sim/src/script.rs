//! Button scripts: input for the tools that play a battle without a player.
//!
//! A script is a list of steps, each a number of frames and what is held
//! during them: `"10:full 8:super1 200"` waits ten frames with a full ki bar,
//! holds the buttons of the first super for eight, then lets go for 200.

use crate::BattleWorld;
use crate::input::{PlayerInput, buttons};
use crate::math;

/// One step of a script.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub frames: u32,
    pub input: PlayerInput,
    /// The second fighter presses the buttons.
    pub by_foe: bool,
    /// What the first fighter holds meanwhile.
    pub held: PlayerInput,
    /// Both fighters press them.
    pub by_both: bool,
    /// The ki bar of whoever presses them fills up first.
    pub full: bool,
    /// The health of who presses them falls to a fifth.
    pub weak: bool,
    /// It falls to the last point.
    pub dying: bool,
    /// Their revival gauge is full.
    pub revived: bool,
    /// The stamina of whoever presses them breaks first.
    pub broken: bool,
    /// The first fighter looks away from the target, as after flying off.
    pub away: bool,
}

impl Step {
    /// What happens to the battle before the step.
    pub fn begin(&self, world: &mut BattleWorld) {
        let target = world.fighters[1].position;
        if self.full || self.broken {
            let movers = if self.by_both {
                0..2
            } else {
                let mover = usize::from(self.by_foe);
                mover..mover + 1
            };
            for mover in &mut world.fighters[movers] {
                if self.full {
                    mover.ki = mover.max_ki;
                }
                if self.broken {
                    let most = mover.max_stamina;
                    mover
                        .stats
                        .start_stamina_break(-1.0, &mut mover.stamina, most);
                }
            }
        }
        if self.revived {
            let stats = &mut world.fighters[usize::from(self.by_foe)].stats;
            stats.revival = stats.revive_energy;
        }
        let fighter = &mut world.fighters[usize::from(self.by_foe)];
        if self.weak {
            fighter.health = fighter.health.min(fighter.max_health / 5.0);
        }
        if self.dying {
            fighter.health = fighter.health.min(1.0);
        }
        let fighter = &mut world.fighters[0];
        if self.away {
            let mut way = fighter.position - target;
            way.y = 0.0;
            fighter.facing = way.normalize_or(fighter.facing);
        }
    }

    /// The input of a tick. The camera looks at the target, if there is one.
    pub fn input(&self, world: &BattleWorld) -> PlayerInput {
        let mut input = self.input;
        if world.lock_target_of(0).is_some() {
            let way = world.fighters[1].position - world.fighters[0].position;
            if way.x != 0.0 || way.z != 0.0 {
                input.camera_yaw = yaw_units(math::atan2(way.x, way.z));
            }
        }
        input
    }

    /// Runs a tick of the battle with `input`.
    pub fn tick(&self, world: &mut BattleWorld, input: PlayerInput) {
        if self.by_both {
            world.step(&[input, input]);
        } else if self.by_foe {
            world.step(&[self.held, input]);
        } else {
            world.step(&[input]);
        }
    }
}

/// An angle as [`PlayerInput::camera_yaw`] has it.
pub fn yaw_units(angle: f32) -> u16 {
    (angle / std::f32::consts::TAU * 65536.0) as i32 as u16
}

/// Reads a script; the error is the word that makes no sense. With `hold`, the
/// first fighter does not let go of its last buttons while the second one
/// presses some.
pub fn parse(script: &str) -> Result<Vec<Step>, String> {
    let mut held = PlayerInput::default();
    let mut read = |word| {
        let (mut step, holds) = parse_step(word)?;
        match (step.by_foe, holds) {
            (true, true) => step.held = held,
            (true, false) => held = PlayerInput::default(),
            (false, _) => held = step.input,
        }
        Ok(step)
    };
    script.split_whitespace().map(&mut read).collect()
}

/// A step, and whether it has the word `hold`.
fn parse_step(step: &str) -> Result<(Step, bool), String> {
    const ULT: u32 = buttons::SKILL_MOD | buttons::ULT_MOD;
    let (frames, held) = step.split_once(':').unwrap_or((step, ""));
    let mut step = Step {
        frames: frames.parse().map_err(|_| frames.to_owned())?,
        input: PlayerInput::default(),
        by_foe: false,
        held: PlayerInput::default(),
        by_both: false,
        full: false,
        weak: false,
        dying: false,
        revived: false,
        broken: false,
        away: false,
    };
    let mut holds = false;
    let input = &mut step.input;
    for name in held.split('+').filter(|n| !n.is_empty()) {
        match name {
            "up" => input.stick_y = 127,
            "down" => input.stick_y = -127,
            "left" => input.stick_x = -127,
            "right" => input.stick_x = 127,
            "light" => input.buttons |= buttons::LIGHT,
            "heavy" => input.buttons |= buttons::HEAVY,
            "ki" => input.buttons |= buttons::KIBLAST,
            "jump" => input.buttons |= buttons::JUMP | buttons::ASCEND,
            "descend" => input.buttons |= buttons::DESCEND,
            "boost" => input.buttons |= buttons::BOOST,
            "guard" => input.buttons |= buttons::GUARD,
            "super1" => input.buttons |= buttons::SKILL_MOD | buttons::LIGHT,
            "super2" => input.buttons |= buttons::SKILL_MOD | buttons::HEAVY,
            "super3" => input.buttons |= buttons::SKILL_MOD | buttons::KIBLAST,
            "super4" => input.buttons |= buttons::SKILL_MOD | buttons::JUMP,
            "ult1" => input.buttons |= ULT | buttons::LIGHT,
            "ult2" => input.buttons |= ULT | buttons::HEAVY,
            "evasive" => input.buttons |= ULT | buttons::JUMP,
            "awoken" => input.buttons |= ULT | buttons::KIBLAST,
            "scouter" => input.buttons |= buttons::SCOUTER,
            "lock" => input.buttons |= buttons::LOCK_ON,
            "switch" => input.buttons |= buttons::SWITCH_TARGET,
            "foe" => step.by_foe = true,
            "hold" => holds = true,
            "both" => step.by_both = true,
            "full" => step.full = true,
            "weak" => step.weak = true,
            "dying" => step.dying = true,
            "revived" => step.revived = true,
            "broken" => step.broken = true,
            "away" => step.away = true,
            _ => return Err(name.to_owned()),
        }
    }
    Ok((step, holds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_hold_buttons_for_frames() {
        let steps = parse("10:full+weak 8:up+super1 3:foe+guard 200").unwrap();
        assert_eq!(steps.len(), 4);
        assert!(steps[0].weak && !steps[1].weak);
        assert!(steps[0].full && steps[0].input.buttons == 0);
        assert_eq!((steps[1].frames, steps[1].input.stick_y), (8, 127));
        assert_eq!(steps[1].input.buttons, buttons::SKILL_MOD | buttons::LIGHT);
        assert!(steps[2].by_foe);
        assert_eq!((steps[3].frames, steps[3].by_foe), (200, false));
        let steps = parse("8:super1 3:foe+light+hold 3:foe+hold 3:foe+light 3:foe+hold").unwrap();
        let held = steps.iter().map(|s| s.held.buttons);
        assert_eq!(
            held.collect::<Vec<_>>(),
            [0, steps[0].input.buttons, steps[0].input.buttons, 0, 0]
        );
        assert!(parse("8:both+light").unwrap()[0].by_both);
        assert_eq!(parse("8:light+jab"), Err("jab".to_owned()));
        assert_eq!(parse("8:jab"), Err("jab".to_owned()));
        assert_eq!(parse("light"), Err("light".to_owned()));
    }
}
