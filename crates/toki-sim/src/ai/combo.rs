//! Strings of light and heavy blows (`AIBehaviorCommonCombo`).

use super::choice::Outcome;
use super::memory::Memory;
use super::{Body, VANISH};
use crate::checksum::{Checksum, StateHasher};
use crate::command::BcmSlot;
use crate::input::buttons::{HEAVY, LIGHT};
use crate::mob_state::MobStateId;

const L: u32 = LIGHT;
const H: u32 = HEAVY;

/// The button of every blow.
const COMBOS: [&[u32]; 9] = [
    &[L, L, L, L, L, L, L, L, L],
    &[L, L, L, L, L, H, H, H, H],
    &[L, H, H],
    &[L, L, H, H],
    &[L, L, L, H, H],
    &[L, L, L, L, H, H],
    &[H, H, H, H, H],
    &[H, L, L, L, L],
    &[H, L, H, L, H],
];
/// The blow of each that can be charged.
const CHARGED: [Option<usize>; 9] = [
    None,
    None,
    Some(1),
    Some(2),
    Some(3),
    Some(4),
    Some(0),
    Some(0),
    Some(0),
];

/// The first action of a blow on the ground or in the air.
const FIRST_BLOW: i32 = 0x12c;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Combo {
    combo: usize,
    /// Blows that were done.
    step: usize,
    /// Frames until the button is pressed again.
    press_time: f32,
    /// Frames that the charged blow is still held.
    charge_time: f32,
    /// The action of the last blow, and of the last one that hit.
    last_action: i32,
    hit_action: i32,
    is_charging: bool,
    is_first: bool,
    has_hit: bool,
    /// The target got out of it with a vanish.
    is_countered: bool,
    /// The first blow is one that rushes to the target.
    rushes: bool,
    can_go_on: bool,
    has_next: bool,
    was_charged: bool,
    is_special: bool,
}

impl Combo {
    pub fn new(combo: usize) -> Self {
        Self {
            combo,
            step: 0,
            press_time: 0.0,
            charge_time: 0.0,
            last_action: 0,
            hit_action: 0,
            is_charging: false,
            is_first: true,
            has_hit: false,
            is_countered: false,
            rushes: false,
            can_go_on: false,
            has_next: true,
            was_charged: false,
            is_special: false,
        }
    }

    /// Presses the button of the next blow as soon as the last one hit and
    /// the action lets it.
    pub fn update(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        let Some(target) = body.target else {
            return Outcome::Over;
        };
        let Some(&blows) = COMBOS.get(self.combo) else {
            return Outcome::Over;
        };
        self.is_countered |= body.receiver(target) == VANISH;
        if self.is_countered {
            m.is_done = true;
            return Outcome::UntilIdleClear;
        }

        let action = body.action();
        if body.hit_last(target) && self.last_action != action {
            self.has_hit = true;
            if body.world.fighters[target].state.id != MobStateId::DamageGuard {
                self.hit_action = action;
            }
        }
        let asked = usize::try_from(m.ints[0]).ok();
        self.can_go_on = false;
        if body.can_cancel(&[0x1, 0x200, 0x400]) {
            let length = asked.map_or(blows.len(), |n| n.min(blows.len()));
            if self.step != length && self.has_next {
                self.can_go_on = true;
            } else if self.is_first {
                // The rules for the time after a combo come in here.
                m.is_after_combo |= !m.is_single;
                self.is_first = false;
                m.add_number(m.adds);
                m.is_done = true;
            }
        }
        if asked.is_some_and(|n| n <= self.step) {
            return Outcome::UntilIdle;
        }
        if (0x2bc..=0x2cd).contains(&action) {
            return Outcome::Running;
        }

        if !matches!(m.ints[1], 0 | 1) {
            m.ints[1] = body.random(2);
        }
        let charges = m.ints[1] == 1;
        let press = blows.get(self.step).copied().unwrap_or(0);
        let can_charge = CHARGED[self.combo] == Some(self.step);
        if self.can_go_on && !self.was_charged && charges && !self.is_charging && can_charge {
            self.charge_time = if m.floats[1] < 0.0 { 30.0 } else { m.floats[1] };
            self.is_charging = true;
        }
        let is_next = if charges && self.is_charging {
            self.hold(press, m, body);
            false
        } else {
            self.tap(press, action, m, body)
        };

        if self.step == 0 {
            self.rushes |= action == 0x1b3;
            self.is_special |= action == 0x14a;
            m.remove_number();
        }
        if !self.is_charging {
            if body.state() == MobStateId::Skill
                && action >= FIRST_BLOW
                && self.has_hit
                && self.last_action != action
            {
                self.count_blow(action, body);
            }
            m.is_charging = false;
        }
        if is_next {
            if self.hit_action != self.last_action && self.step > 1 {
                return Outcome::Abort;
            }
            self.rushes = false;
            self.is_special = false;
            body.press(press);
        }

        if self.step >= 10 || press == 0 {
            if self.last_action != action {
                return Outcome::Over;
            }
            if self.step >= 10 {
                return Outcome::Abort;
            }
        }
        use MobStateId::*;
        if matches!(
            body.state(),
            Damage | DamageAir | DamageGuard | GuardBreak | YorokeDamage | Dokabaki
        ) {
            return Outcome::Abort;
        }
        if action == -1 {
            return Outcome::Running;
        }
        if self.step != 0 {
            if press != 0 {
                return Outcome::UntilIdleClear;
            }
        } else {
            if (self.was_charged || self.is_special) && press != 0 {
                return Outcome::UntilIdleClear;
            }
            if self.rushes {
                if body.is_free() {
                    return Outcome::Over;
                }
                return Outcome::UntilIdle;
            }
        }
        Outcome::Running
    }

    fn hold(&mut self, press: u32, m: &mut Memory, body: &mut Body) {
        const HELD: i32 = 0xcc;
        if self.charge_time <= 0.0 {
            self.press_time = -1.0;
            self.is_charging = false;
            self.was_charged = true;
        }
        body.press(press);
        if body.action() != HELD {
            self.charge_time -= 1.0;
        }
        m.is_charging = true;
    }

    /// Whether the next blow is due.
    fn tap(&mut self, press: u32, action: i32, m: &Memory, body: &mut Body) -> bool {
        const DOWN: f32 = 2.0;
        let mut is_next = false;
        if self.press_time > DOWN {
            body.press(0);
        } else if self.step == 0 {
            if (body.can_cancel(&[0x1]) || action < FIRST_BLOW) && !self.is_charging {
                self.rushes = false;
                body.press(press);
            }
        } else {
            is_next = self.can_go_on && !self.is_charging;
        }
        if self.press_time <= 0.0 {
            let pause = if m.floats[0] < 0.0 { 3.0 } else { m.floats[0] };
            self.press_time = pause + DOWN;
        }
        self.press_time -= 1.0;
        is_next
    }

    fn count_blow(&mut self, action: i32, body: &Body) {
        self.step += 1;
        self.has_hit = false;
        self.last_action = action;
        self.was_charged = false;
        let command = &body.fighter().command;
        self.has_next = command.current_node().is_some_and(|node| {
            let file = command.bcm().file(BcmSlot::Base);
            file.is_some_and(|file| {
                (file.children_of(node.index))
                    .any(|e| matches!(e.bac_id, 0x12c..=0x199 | 0x1e0..=0x1f3))
            })
        });
    }
}

impl Checksum for Combo {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            combo,
            step,
            press_time,
            charge_time,
            last_action,
            hit_action,
            is_charging,
            is_first,
            has_hit,
            is_countered,
            rushes,
            can_go_on,
            has_next,
            was_charged,
            is_special,
        } = self;
        combo.checksum(h);
        step.checksum(h);
        press_time.checksum(h);
        charge_time.checksum(h);
        last_action.checksum(h);
        hit_action.checksum(h);
        for flag in [
            is_charging,
            is_first,
            has_hit,
            is_countered,
            rushes,
            can_go_on,
            has_next,
            was_charged,
            is_special,
        ] {
            flag.checksum(h);
        }
    }
}
