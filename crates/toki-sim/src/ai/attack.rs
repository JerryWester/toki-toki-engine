//! Single attacks and other things that take one press or a few
//! (`AIBehaviorAttack`).

use super::Body;
use super::choice::Outcome;
use super::memory::Memory;
use crate::checksum::{Checksum, StateHasher};
use crate::command::dir;
use crate::input::buttons::{ASCEND, BOOST, GUARD, HEAVY, KIBLAST, LIGHT};
use crate::mob_state::MobStateId;

/// What a time means that the rule leaves open, in frames.
const USUAL_TIME: f32 = 30.0;

/// The throw, the action after it, the chase and the dive that can follow, and
/// the blow at the end.
const THROW: i32 = 0x1a3;
const CHASE: i32 = 0x1a9;
const DIVE: i32 = 0x1ae;

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Attack {
    step: i32,
}

impl Attack {
    pub fn update(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        if body.target.is_none() {
            return Outcome::Over;
        }
        match m.order {
            6 => recover(m, body),
            7 => {
                body.press(0);
                body.press(KIBLAST);
                Outcome::Over
            }
            4 => {
                if self.step == 0 {
                    body.press(0);
                    body.press(GUARD | KIBLAST);
                    m.finish_order();
                }
                self.step += 1;
                Outcome::Over
            }
            30 => self.back_attack(m, body),
            50 => {
                body.press(0);
                body.press(GUARD);
                m.limit = m.ints[0] as f32;
                m.finish_order();
                Outcome::Running
            }
            87 => self.throw(m, body),
            88 => self.break_stamina(m, body),
            90 => self.charge(m, body),
            98 => {
                let f = body.fighter();
                if f.command.can_vanish(&f.mob_view()) {
                    body.press(ASCEND);
                    m.finish_order();
                    m.start_cooldowns(2);
                }
                Outcome::Over
            }
            100 => self.dive(m, body),
            _ => Outcome::Over,
        }
    }

    /// Waits for the fighter to be free, unless the order interrupts.
    fn wait(&mut self, is_ready: bool, body: &Body) {
        if is_ready || body.is_free() || body.is_interrupting() {
            self.step += 1;
        }
    }

    /// Order 30: light with the stick back, held or not.
    fn back_attack(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        match self.step {
            0 => {
                self.wait(false, body);
                if self.step == 1 {
                    if m.ints[0] < 0 {
                        m.ints[0] = body.random(2);
                    }
                    m.ints[0] = m.ints[0].min(1);
                    if m.floats[0] < 0.0 {
                        m.floats[0] = USUAL_TIME;
                    }
                }
            }
            1 => {
                body.press_toward(LIGHT, dir::CHARA_BACK);
                m.elapsed = 0.0;
                self.step = if m.ints[0] == 1 { 2 } else { 3 };
            }
            2 => {
                body.press_toward(LIGHT, dir::CHARA_BACK);
                m.elapsed += 1.0;
                if m.elapsed > m.floats[0] {
                    self.step = 3;
                }
            }
            _ => {
                m.finish_order();
                return Outcome::Over;
            }
        }
        Outcome::Running
    }

    /// Order 88: a blow with a flick forward, which costs stamina.
    fn break_stamina(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        match self.step {
            0 => self.wait(m.steps_after_combo, body),
            1 => {
                let kind = match m.ints[0] {
                    kind if kind < 0 => body.random(2),
                    kind => kind,
                };
                m.finish_order();
                let button = if kind == 1 { HEAVY } else { LIGHT };
                body.press_toward(button, dir::CHARA_FWD | dir::FLICK);
                self.step += 1;
            }
            _ => return Outcome::Over,
        }
        Outcome::Running
    }

    /// Order 100: up for a time, then a heavy blow.
    fn dive(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        match self.step {
            0 if body.fighter().in_air() => return Outcome::Over,
            0 => self.wait(false, body),
            1 => {
                body.press(ASCEND);
                m.elapsed = 0.0;
                if m.floats[0] < 0.0 {
                    m.floats[0] = USUAL_TIME;
                }
                self.step += 1;
            }
            2 => {
                m.elapsed += 1.0;
                if m.elapsed > m.floats[0] {
                    m.finish_order();
                    body.press(HEAVY);
                    self.step += 1;
                }
            }
            _ => return Outcome::Over,
        }
        Outcome::Running
    }

    /// Order 90 (`ChargeAttack`): the blow is held for as long as the rule
    /// says and then let go.
    fn charge(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        match self.step {
            0 => {
                if m.ints[0] < 0 {
                    m.ints[0] = body.random(2);
                }
                self.wait(false, body);
            }
            1 => {
                body.press(ASCEND | LIGHT);
                body.set_jumps(false);
                m.elapsed = 0.0;
                m.remove_number();
                self.step += 1;
            }
            2 => {
                m.add_number(m.adds);
                m.elapsed += 1.0;
                if m.ints[0] >= 0 && m.elapsed >= m.ints[0] as f32 {
                    body.set_jumps(true);
                    body.press(ASCEND);
                    m.ints[0] = -1;
                }
                let action = body.action();
                let is_acting = body.state() == MobStateId::Skill;
                if is_acting && matches!(action, 0x1b9 | 0x1be) {
                    if m.ints[1] != 1 {
                        m.is_done = true;
                    } else if m.elapsed as i32 & 1 == 0 {
                        body.set_jumps(true);
                        body.press(ASCEND);
                    }
                }
                if !is_acting || !matches!(action, 0x1b8 | 0x1b9 | 0x1bd | 0x1be) {
                    body.set_jumps(true);
                    self.step += 1;
                }
            }
            _ => return Outcome::Over,
        }
        Outcome::Running
    }

    /// Order 87 (`ThrowCombo`): a throw, the way after the target, and one
    /// more blow.
    fn throw(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        let action = body.action();
        let is_acting = body.state() == MobStateId::Skill;
        match self.step {
            0 => self.wait(false, body),
            1 => {
                body.press(HEAVY | KIBLAST);
                self.step += 1;
            }
            2 => {
                if action == THROW && is_acting {
                    self.go_on(m);
                } else if is_over(m, 10.0) {
                    return Outcome::Over;
                }
            }
            3 => {
                let has_hit = {
                    let f = body.fighter();
                    (f.shooting.links).contains(&f.mob_action.active_skill_slot())
                };
                if (THROW..=THROW + 1).contains(&action) && has_hit && is_acting {
                    if m.ints[0] < 0 {
                        m.ints[0] = body.random(3);
                    }
                    self.go_on(m);
                } else if is_over(m, 50.0) {
                    return Outcome::Over;
                }
            }
            4 => {
                m.elapsed += 1.0;
                let time = match m.floats[0] {
                    time if time < 0.0 => USUAL_TIME,
                    time => time,
                };
                if m.elapsed < time {
                    return Outcome::Running;
                }
                if m.ints[0] == 1 && self.is_thrown(body) {
                    body.press(ASCEND);
                }
                if m.ints[1] < 0 {
                    m.ints[1] = body.random(3);
                }
                self.go_on(m);
            }
            5 => {
                let next = match m.ints[0] {
                    1 => Some(CHASE),
                    2 => Some(DIVE),
                    _ => None,
                };
                if m.ints[0] == 0 || !self.is_thrown(body) {
                    m.finish_order();
                    return Outcome::Over;
                }
                let Some(next) = next else {
                    return Outcome::Over;
                };
                if next == CHASE {
                    body.press(ASCEND);
                } else {
                    let forward = dir::CHARA_FWD | dir::CHARA_BACK | dir::CHARA_LEFT;
                    body.press_toward(ASCEND, forward | dir::CHARA_RIGHT);
                }
                if action == next && is_acting {
                    self.go_on(m);
                    if next == DIVE {
                        self.step += 2;
                        m.finish_order();
                    }
                } else if is_over(m, 50.0) {
                    return Outcome::Over;
                }
            }
            6 => {
                const NEAR: f32 = 3.0;
                if body.own_feet().distance(m.goal) >= NEAR {
                    m.elapsed += 1.0;
                    return Outcome::Running;
                }
                match m.ints[1] {
                    1 => body.press(LIGHT),
                    2 => body.press(HEAVY),
                    _ => self.step = 7,
                }
                self.step += 1;
            }
            7 => {
                if is_acting && matches!(action, 0x1aa | 0x1ab) {
                    return Outcome::Running;
                }
                m.is_after_combo = true;
                m.finish_order();
                self.step += 1;
            }
            _ => return Outcome::Over,
        }
        Outcome::Running
    }

    fn go_on(&mut self, m: &mut Memory) {
        m.elapsed = 0.0;
        self.step += 1;
    }

    /// `Mob::GetVec1f20` (0x1400c8a20): the target flies and cannot recover
    /// yet.
    fn is_thrown(&self, body: &Body) -> bool {
        use MobStateId::*;
        body.target().is_some_and(|t| {
            let flies = matches!(
                t.state.id,
                Bound | DownRecovery | FloatDown | BlowDown | SpinDown | WallDown
            );
            flies && t.damage.recovery_lock > 0.0
        })
    }
}

/// Order 6: out of a fall, or back on its feet.
fn recover(m: &mut Memory, body: &mut Body) -> Outcome {
    body.press(0);
    if body.fighter().damage.recovery_lock > 0.0 {
        return Outcome::Over;
    }
    if body.state() == MobStateId::DownRecovery {
        return Outcome::Abort;
    }
    body.press(ASCEND | BOOST);
    m.finish_order();
    if body.random(3) == 0 {
        let way = glam::Vec3::new(body.share(), 0.0, body.share());
        body.tilt(way);
    }
    Outcome::Over
}

/// Counts one more frame.
fn is_over(m: &mut Memory, limit: f32) -> bool {
    m.elapsed += 1.0;
    m.elapsed > limit
}

impl Checksum for Attack {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { step } = self;
        step.checksum(h);
    }
}
