//! What the AI knows and wants (`BattleAIMemory`).

use glam::Vec3;

use super::Body;
use crate::checksum::{Checksum, StateHasher};
use crate::mob_state::MobStateId;

/// Frames until the AI may match its target's height again, and for how long
/// it may (`+0x168`; the game counts at half speed to 20 and 3 seconds).
const LEVEL_PAUSE: f32 = 40.0 * 60.0;
const LEVEL_TIME: f32 = 6.0 * 60.0;

/// Something to do, and what comes with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Order {
    pub order: i32,
    pub ints: [i32; 2],
    pub floats: [f32; 3],
    /// Frames until it is given up.
    pub limit: f32,
    /// Seconds without an order afterwards, -1 for none.
    pub pause: f32,
    /// What it does to [`Memory::numbers`] at its end.
    pub adds: i16,
    pub removes: i16,
    /// A number that is added after `delay` frames.
    pub adds_later: i16,
    pub delay: i32,
    /// Seconds until the same rule can come again, and its number.
    pub cooldown: f32,
    pub cooldown_id: i32,
    /// A single blow, which the rules for the time after a combo ignore.
    pub is_single: bool,
}

impl Default for Order {
    fn default() -> Self {
        Self {
            order: 0,
            ints: [-1; 2],
            floats: [-1.0; 3],
            limit: 0.0,
            pause: -1.0,
            adds: 0,
            removes: 0,
            adds_later: 0,
            delay: -1,
            cooldown: 0.0,
            cooldown_id: -1,
            is_single: false,
        }
    }
}

/// Buttons that go on being held after the behaviour is done (0x140070810).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Hold {
    pub is_active: bool,
    pub buttons: u32,
    /// Frames to hold them; below 0 not (any more).
    pub hold: f32,
    /// Frames until they are pressed once more; below 0 not.
    pub delay: f32,
    time: f32,
    total: f32,
}

impl Hold {
    /// 0x14007d6a0.
    pub fn start(&mut self, buttons: u32, hold: f32, delay: f32) {
        if !self.is_active {
            *self = Self {
                is_active: true,
                buttons,
                hold,
                delay,
                time: 0.0,
                total: 0.0,
            };
        }
    }

    /// The buttons to press now.
    pub fn tick(&mut self, state: MobStateId) -> Option<u32> {
        const LONGEST: f32 = 100.0;
        const AGAIN: f32 = 5.0;
        if !self.is_active {
            return None;
        }
        self.total += 1.0;
        if state != MobStateId::Skill && self.total >= LONGEST {
            *self = Self::default();
            return None;
        }
        self.time += 1.0;
        if self.hold >= 0.0 {
            let pressed = self.buttons;
            if self.time > self.hold {
                self.hold = -1.0;
                self.time = 0.0;
                if self.delay <= 0.0 {
                    *self = Self::default();
                }
            }
            return Some(pressed);
        }
        if self.delay < 0.0 {
            *self = Self::default();
            return None;
        }
        if self.time < self.delay {
            return None;
        }
        if self.time <= self.delay + AGAIN {
            return Some(self.buttons);
        }
        *self = Self::default();
        Some(0)
    }
}

/// A rule that has to wait before it can come again (`+0x30`, `+0x230`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cooldown {
    id: i32,
    /// What starts it: 0 the order, 1 a counter, 2 a vanish.
    kind: i32,
    /// Seconds left once it runs.
    seconds: f32,
    is_running: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Memory {
    pub mode: i32,
    /// `m_action`: -1 until it is looked at again.
    pub situation: i32,
    /// Hangs back with the rules of the weakest modes.
    pub is_passive: bool,
    /// The table of the section to choose from.
    pub table: i32,
    pub order: i32,
    /// Frames that the order has been running, and may.
    pub time: f32,
    pub limit: f32,
    pub pause: f32,
    /// How far the target is: 0 near, 1 in the middle, 2 far, 3 out of reach.
    pub range: i32,
    /// Its feet, and the way there.
    pub goal: Vec3,
    pub way: Vec3,
    /// The same as `range` for the first enemy.
    pub enemy_range: i32,
    pub ints: [i32; 2],
    pub floats: [f32; 3],
    /// Frames, as each behaviour counts them.
    pub elapsed: f32,
    /// Frames since order 51 or the last change of mode.
    pub stopwatch: f32,
    pub timers: [(bool, f32); 4],
    /// What `AIBehaviorSpecial` does (`m_special184`).
    pub step: i32,
    pub hold: Hold,
    /// The rules for the time after a combo apply (`+0x1a0`).
    pub is_after_combo: bool,
    /// Section and table of the skill's script (`+0x1a4`, `+0x1a8`).
    pub script: (i32, i32),
    /// The skill that is being used, -1 for none, and the AI mode after it.
    pub skill_slot: i32,
    pub mode_after: i32,
    pub can_go_up: bool,
    pub can_go_down: bool,
    /// The step attack goes on from a combo (`+0x1c8`).
    pub steps_after_combo: bool,
    /// The same for a skill (`+0x1cc`).
    pub skill_after_combo: bool,
    pub adds: i16,
    pub removes: i16,
    /// Numbers that rules leave for each other.
    pub numbers: Vec<i16>,
    /// The order may be interrupted now (`BattleAIQueue::m_unk18`).
    pub is_done: bool,
    /// A charged blow is held (`m_unk34`).
    pub is_charging: bool,
    /// Ki blasts: held rather than tapped, steered, and changing between both
    /// (`m_unk38`, `m_unk3c`, `m_unk40`).
    pub holds_blast: bool,
    pub steers_blast: bool,
    pub varies_blast: bool,
    pub adds_later: i16,
    pub delay: f32,
    pub delay_elapsed: f32,
    /// The order after this one (`+0x10`).
    pub follow_up: Option<Order>,
    /// [`Order::is_single`] of this one.
    pub is_single: bool,
    /// The state one tick ago (`+0x224`).
    pub last_state: Option<MobStateId>,
    /// Whether it may match the target's height, and for how long that has
    /// been so.
    pub can_level: bool,
    level_time: f32,
    cooldowns: Vec<Cooldown>,
}

impl Memory {
    pub fn new(mode: i32) -> Self {
        Self {
            mode,
            situation: -1,
            is_passive: false,
            table: 0,
            order: 0,
            time: 0.0,
            limit: 0.0,
            pause: -1.0,
            range: 3,
            goal: Vec3::ZERO,
            way: Vec3::Z,
            enemy_range: 3,
            ints: [-1; 2],
            floats: [-1.0; 3],
            elapsed: 0.0,
            stopwatch: 0.0,
            timers: [(false, 0.0); 4],
            step: -1,
            hold: Hold::default(),
            is_after_combo: false,
            script: (0, 0),
            skill_slot: -1,
            mode_after: -1,
            can_go_up: false,
            can_go_down: false,
            steps_after_combo: false,
            skill_after_combo: false,
            adds: 0,
            removes: 0,
            numbers: Vec::new(),
            is_done: false,
            is_charging: false,
            holds_blast: false,
            steers_blast: false,
            varies_blast: false,
            adds_later: 0,
            delay: 0.0,
            delay_elapsed: 0.0,
            follow_up: None,
            is_single: false,
            last_state: None,
            can_level: true,
            level_time: 0.0,
            cooldowns: Vec::new(),
        }
    }

    /// `BattleAI::SetMode`.
    pub fn set_mode(&mut self, mode: i32) {
        self.mode = mode;
        self.situation = -1;
        self.table = 0;
    }

    /// The clocks (0x14007d830).
    pub fn tick(&mut self) {
        self.stopwatch += 1.0;
        for (runs, time) in &mut self.timers {
            if *runs {
                *time += 1.0;
            }
        }
        if !self.can_level {
            self.level_time += 1.0;
            if self.level_time >= LEVEL_PAUSE {
                self.can_level = true;
                self.level_time = 0.0;
            }
        } else if self.order == 0x31 {
            self.level_time += 1.0;
            if self.level_time >= LEVEL_TIME {
                self.can_level = false;
                self.level_time = 0.0;
            }
        } else {
            self.level_time = 0.0;
        }
    }

    /// Where the target is (0x1400760c0).
    pub fn look(&mut self, body: &Body, ranges: [f32; 3]) {
        let own = body.own_feet();
        let range_of = |index: Option<usize>| {
            index.map_or(3, |i| {
                let distance = body.feet(i).distance(own);
                ranges.iter().filter(|&&r| distance > r).count() as i32
            })
        };
        self.range = range_of(body.target);
        self.enemy_range = range_of(body.first_enemy());
        match body.target {
            Some(target) => {
                self.goal = body.feet(target);
                self.way = (self.goal - own).normalize_or(body.fighter().facing);
            }
            None => self.way = body.fighter().facing,
        }
    }

    /// 0x14007d470.
    pub fn finish_order(&mut self) {
        self.remove_number();
        self.add_number(self.adds);
    }

    /// 0x14007d580.
    pub fn remove_number(&mut self) {
        match self.removes {
            0 => {}
            -1 => self.numbers.clear(),
            n => self.numbers.retain(|&x| x != n),
        }
    }

    /// 0x14007d640.
    pub fn add_number(&mut self, number: i16) {
        if number != 0 && !self.numbers.contains(&number) {
            self.numbers.push(number);
        }
    }

    /// Adds the number that waits, and lets other orders in (0x1400764b0).
    pub fn tick_delay(&mut self) {
        if self.delay <= self.delay_elapsed {
            return;
        }
        self.delay_elapsed += 1.0;
        if self.delay <= self.delay_elapsed {
            self.adds = self.adds_later;
            self.is_after_combo = true;
            self.is_done = true;
            self.add_number(self.adds);
        }
    }

    /// 0x14007d040: the fighter is still in what the order began.
    pub fn is_settling(&self, body: &Body) -> bool {
        use MobStateId::*;
        let state = body.state();
        if let Some(last @ (Skill | LockSkill | LockSkillDamage)) = self.last_state
            && last != state
        {
            return false;
        }
        match state {
            Guard | Bound | Wakeup | DownRecovery | LockSkill | LockSkillDamage => true,
            Down => !body.fighter().stats.ko,
            Skill => !self.hold.is_active,
            _ => false,
        }
    }

    /// Notes a cooldown, which [`Self::start_cooldowns`] sets off.
    pub fn add_cooldown(&mut self, id: i32, kind: i32, seconds: f32) {
        if seconds > 0.0 && !self.cooldowns.iter().any(|c| c.id == id && c.is_running) {
            self.cooldowns.retain(|c| c.id != id);
            self.cooldowns.push(Cooldown {
                id,
                kind,
                seconds,
                is_running: false,
            });
        }
    }

    /// 0x14007cb50.
    pub fn start_cooldowns(&mut self, kind: i32) {
        for c in &mut self.cooldowns {
            c.is_running |= c.kind == kind;
        }
    }

    pub fn end_cooldown(&mut self, id: i32) {
        self.cooldowns.retain(|c| c.id != id);
    }

    pub fn tick_cooldowns(&mut self) {
        self.cooldowns.retain_mut(|c| {
            if c.is_running {
                c.seconds -= 1.0 / 60.0;
            }
            c.seconds > 0.0
        });
    }

    /// Drops the ones that nothing has started (0x14007ce20).
    pub fn forget_cooldowns(&mut self) {
        self.cooldowns.retain(|c| c.is_running);
    }

    /// 0x14007cea0.
    pub fn is_cooling(&self, id: i32) -> bool {
        self.cooldowns.iter().any(|c| c.id == id && c.is_running)
    }
}

impl Checksum for Order {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            order,
            ints,
            floats,
            limit,
            pause,
            adds,
            removes,
            adds_later,
            delay,
            cooldown,
            cooldown_id,
            is_single,
        } = self;
        is_single.checksum(h);
        order.checksum(h);
        ints[..].checksum(h);
        floats[..].checksum(h);
        limit.checksum(h);
        pause.checksum(h);
        adds.checksum(h);
        removes.checksum(h);
        adds_later.checksum(h);
        delay.checksum(h);
        cooldown.checksum(h);
        cooldown_id.checksum(h);
    }
}

impl Checksum for Hold {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            is_active,
            buttons,
            hold,
            delay,
            time,
            total,
        } = self;
        is_active.checksum(h);
        buttons.checksum(h);
        hold.checksum(h);
        delay.checksum(h);
        time.checksum(h);
        total.checksum(h);
    }
}

impl Checksum for Cooldown {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            kind,
            seconds,
            is_running,
        } = self;
        id.checksum(h);
        kind.checksum(h);
        seconds.checksum(h);
        is_running.checksum(h);
    }
}

impl Checksum for Memory {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            mode,
            situation,
            is_passive,
            table,
            order,
            time,
            limit,
            pause,
            range,
            goal,
            way,
            enemy_range,
            ints,
            floats,
            elapsed,
            stopwatch,
            timers,
            step,
            hold,
            is_after_combo,
            script,
            skill_slot,
            mode_after,
            can_go_up,
            can_go_down,
            steps_after_combo,
            skill_after_combo,
            adds,
            removes,
            numbers,
            is_done,
            is_charging,
            holds_blast,
            steers_blast,
            varies_blast,
            adds_later,
            delay,
            delay_elapsed,
            follow_up,
            is_single,
            last_state,
            can_level,
            level_time,
            cooldowns,
        } = self;
        for v in [
            mode,
            situation,
            table,
            order,
            range,
            enemy_range,
            step,
            &script.0,
            &script.1,
            skill_slot,
            mode_after,
        ] {
            v.checksum(h);
        }
        for v in [
            time,
            limit,
            pause,
            elapsed,
            stopwatch,
            delay,
            delay_elapsed,
            level_time,
        ] {
            v.checksum(h);
        }
        for v in [
            is_after_combo,
            can_go_up,
            can_go_down,
            steps_after_combo,
            skill_after_combo,
            is_done,
            is_charging,
            holds_blast,
            steers_blast,
            varies_blast,
            is_single,
            can_level,
            is_passive,
        ] {
            v.checksum(h);
        }
        goal.checksum(h);
        way.checksum(h);
        ints[..].checksum(h);
        floats[..].checksum(h);
        for (runs, time) in timers {
            runs.checksum(h);
            time.checksum(h);
        }
        hold.checksum(h);
        adds.checksum(h);
        removes.checksum(h);
        adds_later.checksum(h);
        numbers.checksum(h);
        follow_up.checksum(h);
        last_state.map(|s| s as u8).checksum(h);
        cooldowns.checksum(h);
    }
}
