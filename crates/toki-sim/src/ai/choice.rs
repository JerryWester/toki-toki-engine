//! Which order comes next, and how it starts and ends.

use toki_formats::ai::AiRule;

use super::attack::Attack;
use super::combo::Combo;
use super::memory::Order;
use super::moves::Move;
use super::skill::{self, Skill};
use super::{AiData, BattleAi, Body, Memory};
use crate::checksum::{Checksum, StateHasher};
use crate::mob_state::MobStateId;

/// `MainSystem` tunables (0x141494d80): how high the eyes are, and how much
/// nearer than the target a wall has to be to matter.
pub(super) const EYES: f32 = 1.0;
const WALL_DISTANCE: f32 = 2.0;

/// What a behaviour says after a tick (`IAiBehavior::Result`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// 0 and 4: it is over.
    Over,
    Running,
    /// Done, but the order lasts until nothing plays any more.
    UntilIdle,
    /// The same, and what was pressed is forgotten then.
    UntilIdleClear,
    /// Over at once, whatever the fighter is doing.
    Abort,
    /// The skill's script says what comes next.
    Script,
    /// [`Memory::follow_up`] comes next.
    FollowUp,
}

/// What has become of the order (`AiBehaviorControl::Update`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    Over,
    Running,
    Script,
    FollowUp,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Behavior {
    /// Walks, waits, or holds buttons.
    Footwork,
    Attack(Attack),
    Combo(Combo),
    Move(Move),
    Skill(Skill),
}

impl Behavior {
    fn update(&mut self, memory: &mut Memory, body: &mut Body) -> Outcome {
        match self {
            Self::Footwork => footwork(memory, body),
            Self::Attack(attack) => attack.update(memory, body),
            Self::Combo(combo) => combo.update(memory, body),
            Self::Move(moves) => moves.update(memory, body),
            Self::Skill(skill) => skill.update(memory, body),
        }
    }
}

/// `AIBehaviorFootwork`.
fn footwork(memory: &mut Memory, body: &mut Body) -> Outcome {
    /// `s_buttons` of `AIBehaviorFootwork::Press`.
    const BUTTONS: [u32; 11] = [
        0x1, 0x2, 0x4, 0x80_0000, 0x7_0111, 0x7_0212, 0x7_0414, 0x87_0810, 0x7_1031, 0x7_2032,
        0x87_8030,
    ];
    match memory.order {
        2 => {
            let drawn = body.random(3);
            let way = match memory.ints[1] {
                way @ 0..=3 => way,
                _ => drawn,
            };
            memory.ints[1] = way;
            let aside = super::moves::aside(memory.way);
            body.tilt(match way {
                0 => aside,
                1 => -aside,
                2 => memory.way,
                _ => -memory.way,
            });
            memory.elapsed += 1.0;
            if memory.ints[0] > 0 && memory.elapsed > memory.ints[0] as f32 {
                memory.finish_order();
                return Outcome::Abort;
            }
            Outcome::Running
        }
        27 => {
            memory.limit = memory.ints[0] as f32;
            memory.finish_order();
            Outcome::Running
        }
        103 => {
            let index = usize::try_from(memory.ints[0]).ok();
            body.press(index.and_then(|i| BUTTONS.get(i)).copied().unwrap_or(0));
            memory.elapsed += 1.0;
            if memory.elapsed < memory.floats[0] {
                return Outcome::Running;
            }
            memory.finish_order();
            Outcome::Over
        }
        _ => Outcome::Over,
    }
}

/// Orders that use one certain skill.
fn is_skill_order(order: i32) -> bool {
    matches!(order, 5 | 8..=13 | 96 | 118)
}

/// Whether a hit ends the order (0x140075010).
fn yields_to_hits(order: i32) -> bool {
    !matches!(order, 1 | 5 | 50 | 64 | 98 | 103 | 119)
}

/// Frames until an order is given up (0x140074440).
fn limit_of(order: i32) -> f32 {
    match order {
        8..=13 | 65..=73 | 96 | 104 => 500.0,
        87 | 90 => 300.0,
        _ => 100.0,
    }
}

impl From<&AiRule> for Order {
    fn from(rule: &AiRule) -> Self {
        let waits = rule.adds_after > 0;
        Self {
            order: rule.order,
            ints: rule.ints,
            floats: rule.floats,
            limit: limit_of(rule.order),
            pause: rule.pause,
            adds: if waits { 0 } else { rule.adds },
            removes: rule.removes,
            adds_later: if waits { rule.adds } else { 0 },
            delay: rule.adds_after,
            cooldown: rule.cooldown,
            cooldown_id: rule.cooldown_id,
            is_single: false,
        }
    }
}

impl BattleAi {
    /// Goes on with the order, or takes a new one (0x140075720).
    pub(super) fn choose(&mut self, data: &AiData, body: &mut Body) {
        self.memory.forget_cooldowns();
        self.memory.tick_cooldowns();
        let progress = self.update_behavior(body);
        self.memory.last_state = Some(body.state());
        if progress == Progress::Over {
            self.memory.delay = 0.0;
            self.memory.delay_elapsed = 0.0;
        }
        let waits = |m: &Memory| m.delay > m.delay_elapsed;
        let is_free =
            matches!(progress, Progress::Over | Progress::FollowUp) && !waits(&self.memory);
        if progress == Progress::Script {
            self.go_on_with_skill(body);
        }
        if body.is_interrupting()
            && (is_free || self.memory.is_done || body.action_serial() != self.interrupted)
        {
            body.set_interrupting(false);
        }
        if is_free {
            self.memory.is_done = false;
        }
        if is_skill_order(self.memory.order) {
            if progress != Progress::Over && !self.memory.is_done {
                self.memory.tick_delay();
                return;
            }
            if progress == Progress::Over {
                if self.memory.mode_after >= 0 {
                    self.memory.set_mode(self.memory.mode_after);
                }
                self.memory.script = (0, 0);
                self.memory.skill_slot = -1;
                self.memory.mode_after = -1;
                self.memory.step = -1;
            }
        }
        if waits(&self.memory) {
            self.memory.tick_delay();
            if waits(&self.memory) {
                return;
            }
        }

        let mut next = None;
        let mut is_settled = false;
        if is_free {
            next = self.pause_order(data, body);
            if next.is_none() && progress == Progress::FollowUp {
                next = self.memory.follow_up;
            }
            is_settled = next.is_some();
            if !is_settled {
                next = self.draw(data, body, false);
            }
        }
        let mut is_taken = false;
        if !is_settled {
            let ends_on_hit = self.ends_on_hit;
            match self.draw(data, body, true) {
                None => self.ends_on_hit = ends_on_hit,
                Some(order) => {
                    next = Some(order);
                    if (is_free || self.memory.is_done) && self.can_interrupt(&order, body) {
                        self.ends_on_hit = false;
                        self.interrupted = body.action_serial();
                        body.set_interrupting(true);
                        self.memory.is_done = false;
                        is_taken = true;
                    }
                }
            }
        }
        if self.wants_to_recover(data, body) {
            next = Some(Order {
                order: 6,
                limit: 200.0,
                ..Order::default()
            });
            self.ends_on_hit = false;
            is_taken = true;
        }
        if !body.fighter().stats.ko && self.ends_on_hit && is_struck(body.state()) {
            self.behavior = None;
            self.memory.order = 0;
            self.memory.hold = Default::default();
            return;
        }
        let next = next.unwrap_or_default();
        self.memory.steps_after_combo = self.follows_combo && next.order == 0x58;
        if !is_taken && !is_free {
            self.memory.is_after_combo = false;
            return;
        }
        self.memory.follow_up = None;
        self.start(data, body, next);
        self.follows_combo = false;
        self.memory.is_after_combo = false;
    }

    /// Between two orders, some settings have it wait a little.
    fn pause_order(&self, data: &AiData, body: &mut Body) -> Option<Order> {
        let memory = &self.memory;
        let [least, most] = self.setting(data)?.pause;
        let waits =
            memory.pause > 0.0 && memory.order != 2 && most > least && yields_to_hits(memory.order);
        waits.then(|| Order {
            order: 2,
            limit: ((least + body.random(most - least)) as f32 + memory.pause) * 60.0,
            ..Order::default()
        })
    }

    /// Draws one of the rules that apply (0x1400745d0): those for a fighter
    /// that is free, or those that may interrupt an order.
    fn draw(&mut self, data: &AiData, body: &mut Body, interrupts: bool) -> Option<Order> {
        self.ends_on_hit = true;
        let table = match (interrupts, self.memory.is_after_combo) {
            (false, _) => self.memory.table,
            (true, false) => -1,
            (true, true) => -2,
        };
        let mut found: Vec<(&AiRule, i32)> = Vec::new();
        for rule in self.rules(data) {
            if rule.interrupts == interrupts
                && !rule.is_disabled
                && rule.table == table
                && self.applies(rule, body)
                && rule.order != 0
                && !lacks_skill(rule.order, body)
                && (self.memory.can_level || rule.order != 0x31)
            {
                found.push((rule, self.weight(rule, body)));
            }
        }
        let rule = *body.draw(&found)?;
        self.ends_on_hit = yields_to_hits(rule.order);
        if table == -2 {
            self.follows_combo = true;
        }
        Some(Order::from(rule))
    }

    /// Random ultimates get more likely in the course of a battle.
    fn weight(&self, rule: &AiRule, body: &Body) -> i32 {
        const RANDOM_ULTIMATE: i32 = 0x52;
        if rule.order != RANDOM_ULTIMATE || body.world.training.is_some() {
            return rule.weight;
        }
        let by = (body.world.elapsed_seconds() / 12.0).clamp(1.0, 25.0);
        (rule.weight as f32 * by) as i32
    }

    /// 0x140071580: whether the new order can cut the current action short.
    fn can_interrupt(&self, new: &Order, body: &Body) -> bool {
        use MobStateId::*;
        let is_new = !matches!(new.order, 0 | 6 | 27)
            && (new.order != 2 || matches!(new.ints[1], 1..=4))
            && new.order != self.memory.order
            && new.pause == -1.0;
        let is_hurt = matches!(
            body.state(),
            Bound
                | Down
                | Damage
                | DamageAir
                | GuardBreak
                | YorokeDamage
                | FloatDown
                | BlowDown
                | SpinDown
                | WallDown
                | KuzureDown
                | LockSkillDamage
        );
        if !is_new || is_hurt || body.fighter().stats.ko {
            return false;
        }
        let on_ground = !body.fighter().in_air();
        let kind = new.ints[0];
        let move_or = |is_other: bool, other: u32| -> Vec<u32> {
            if is_other {
                vec![0x2, other]
            } else {
                vec![0x2]
            }
        };
        let categories = match new.order {
            2 | 4 | 21 | 102 => vec![0x2],
            3 => move_or(kind <= 2, 0x8000),
            5 | 96 => vec![0x1, 0x1000],
            8..=11 | 74..=81 | 97 => vec![0x1, 0x200],
            12 | 13 | 82..=86 => vec![0x1, 0x400],
            28 | 99 => move_or(matches!(kind, 1 | 2), 0x8000),
            29 | 31 | 89 => vec![0x2, 0x8000],
            30 => vec![0x1, 0x80],
            49 | 101 => move_or(on_ground, 0x2000),
            50 => vec![0x2, 0x4000],
            65..=73 | 87 | 90 | 104 => vec![0x1, 0x100],
            88 => vec![0x1],
            98 => vec![0x1, 0x800],
            100 => vec![0x2, 0x2000],
            103 if kind <= 1 => vec![0x1, 0x100],
            103 if kind == 3 => move_or(on_ground, 0x2000),
            _ => return true,
        };
        body.can_cancel(&categories)
    }

    /// Rolls once per hit whether it gets up at once, when it could
    /// (0x140075c02).
    fn wants_to_recover(&mut self, data: &AiData, body: &mut Body) -> bool {
        if !body.fighter().is_knocked_down() {
            self.rolled_at = self.hits;
            return false;
        }
        let may_roll = body.fighter().waits_to_recover()
            && self.memory.order != 6
            && self.rolled_at != self.hits;
        if !may_roll {
            return false;
        }
        self.rolled_at = self.hits;
        let of_setting = || self.setting(data).map_or(0, |s| i32::from(s.recovery));
        self.recovery.unwrap_or_else(of_setting) > body.random(100)
    }

    /// `AiBehaviorControl::Update`.
    fn update_behavior(&mut self, body: &mut Body) -> Progress {
        let is_new = std::mem::take(&mut self.is_new);
        let is_in_time = self.memory.time < self.memory.limit;
        let mut outcome = Outcome::Over;
        match self.memory.order {
            0 => {}
            3 | 22..=26 | 29 | 121 => outcome = self.run(body),
            _ if is_in_time => outcome = self.run(body),
            _ => {}
        }
        match outcome {
            Outcome::Script => return Progress::Script,
            Outcome::FollowUp => return Progress::FollowUp,
            Outcome::Abort => {}
            Outcome::Over => {
                // Order 103 does not wait for what it has begun.
                let ends_now = self.memory.order == 103 && is_in_time;
                if !ends_now && (is_new || self.memory.is_settling(body)) {
                    return Progress::Running;
                }
                if ends_now {
                    return Progress::Over;
                }
            }
            _ => return Progress::Running,
        }
        self.behavior = None;
        Progress::Over
    }

    /// `AiBehaviorControl::Run`.
    fn run(&mut self, body: &mut Body) -> Outcome {
        /// The action in which a counter holds a fighter still.
        const HELD: i32 = 0xcc;
        let Some(behavior) = &mut self.behavior else {
            return Outcome::Over;
        };
        if body.action() == HELD && !self.memory.is_charging {
            return Outcome::Running;
        }
        let outcome = behavior.update(&mut self.memory, body);
        let is_idle = self.memory.time != 0.0 && body.is_free();
        match outcome {
            Outcome::UntilIdle if is_idle => Outcome::Over,
            Outcome::UntilIdleClear if is_idle => {
                body.world.fighters[body.me].command.clear_input_ring();
                Outcome::Over
            }
            Outcome::Running | Outcome::UntilIdle | Outcome::UntilIdleClear => {
                self.memory.time += 1.0;
                Outcome::Running
            }
            Outcome::Script => {
                self.memory.time += 1.0;
                outcome
            }
            _ => outcome,
        }
    }

    /// Takes the order (0x1400750c0, 0x140070dc0).
    fn start(&mut self, data: &AiData, body: &mut Body, mut new: Order) {
        if !self.follows_combo && self.is_walled_off(&new, body) {
            // Gets around the wall first.
            new.order = 3;
            new.ints[1] = 5;
            new.adds = 0;
        }
        let memory = &mut self.memory;
        memory.order = new.order;
        memory.ints = new.ints;
        memory.floats = new.floats;
        memory.limit = new.limit;
        memory.pause = new.pause;
        memory.adds = new.adds;
        memory.removes = new.removes;
        memory.adds_later = new.adds_later;
        memory.delay = new.delay as f32;
        memory.delay_elapsed = 0.0;
        memory.is_single = new.is_single;
        memory.time = 0.0;
        memory.elapsed = 0.0;
        self.guards = false;
        self.just_guards = false;
        self.behavior = None;
        if new.order != 64 {
            memory.table = 0;
        }
        self.begin(body);
        let is_told = matches!(self.memory.order, 1 | 20 | 51..=63);
        if !is_told && let Some(setting) = self.setting(data) {
            let (guard, just_guard) = (setting.guard, setting.just_guard);
            self.guards = i32::from(guard) > body.random(100);
            self.just_guards = self.guards && i32::from(just_guard) > body.random(100);
        }
        if self.memory.order != 0 {
            let kind = match self.memory.order {
                98 => 2,
                121 => 1,
                _ => 0,
            };
            (self.memory).add_cooldown(new.cooldown_id, kind, new.cooldown);
            self.memory.start_cooldowns(0);
        }
    }

    /// Does what the order says at once, or creates its behaviour.
    fn begin(&mut self, body: &mut Body) {
        let memory = &mut self.memory;
        if let Some(slot) = skill::draw_slot(memory.order, memory.range, body) {
            memory.order = slot.map_or(0, skill::order_of);
            memory.limit = limit_of(memory.order);
        }
        let int = memory.ints[0];
        match memory.order {
            1 => memory.set_mode(int),
            2 | 27 | 103 => self.set_behavior(Behavior::Footwork),
            3 | 21 | 28 | 29 | 31 | 49 | 89 | 99 | 101 | 102 => {
                self.set_behavior(Behavior::Move(Move::default()));
            }
            4 | 6 | 7 | 30 | 50 | 87 | 88 | 90 | 98 | 100 | 119 => {
                self.set_behavior(Behavior::Attack(Attack::default()));
            }
            51 => memory.stopwatch = 0.0,
            // Four clocks: start again, run, stop.
            52..=63 => {
                let at = (memory.order - 52) as usize;
                let (runs, time) = &mut memory.timers[at / 3];
                match at % 3 {
                    0 => *time = 0.0,
                    1 => *runs = true,
                    _ => *runs = false,
                }
            }
            64 => memory.table = int.max(0),
            65..=73 => {
                let combo = memory.order - 65;
                self.set_behavior(Behavior::Combo(Combo::new(combo as usize)));
            }
            104 => {
                let combo = body.random(9);
                self.set_behavior(Behavior::Combo(Combo::new(combo as usize)));
            }
            122 => {
                memory.end_cooldown(int);
                memory.finish_order();
            }
            order if is_skill_order(order) => self.begin_skill(body),
            _ => {}
        }
    }

    fn set_behavior(&mut self, behavior: Behavior) {
        self.behavior = Some(behavior);
        self.is_new = true;
    }

    fn begin_skill(&mut self, body: &mut Body) {
        let memory = &mut self.memory;
        let slot = skill::slot_of(memory.order).filter(|&slot| body.can_use(slot, memory.range));
        let Some(slot) = slot else {
            memory.order = 0;
            return;
        };
        memory.skill_slot = slot as i32;
        memory.mode_after = memory.ints[0];
        memory.skill_after_combo = self.follows_combo;
        memory.step = 0;
        memory.script = (0, 0);
        self.go_on_with_skill(body);
        self.set_behavior(Behavior::Skill(Skill::default()));
    }

    /// Has the script of the skill say how to press its buttons (0x140070c50,
    /// 0x140074c00). Without one they are pressed once.
    fn go_on_with_skill(&mut self, body: &mut Body) {
        let slot = self.memory.skill_slot as usize;
        let own = (self.memory.ints, self.memory.floats);
        let bac = body.fighter().mob_action.bac().clone();
        let info = bac.skill_info.get(slot).and_then(Option::as_ref);
        let (section, table) = self.memory.script;
        let rules = info
            .and_then(|info| info.script.as_deref())
            .and_then(|script| script.section(section));
        match rules {
            None => self.memory.step = skill::PRESS,
            Some(rules) => {
                for table in [table, -1] {
                    let mut found = Vec::new();
                    for rule in rules {
                        let is_for_now = !rule.is_disabled && rule.table == table;
                        if is_for_now && self.applies(rule, body) {
                            found.push((rule, rule.weight));
                        }
                    }
                    if let Some(rule) = body.draw(&found) {
                        self.memory.step = rule.order;
                        self.memory.ints = rule.ints;
                        self.memory.floats = rule.floats;
                    }
                }
            }
        }
        self.memory.time = 0.0;
        self.memory.elapsed = 0.0;
        if self.memory.order == skill::KI_BLAST && self.memory.step != 0 {
            self.vary_ki_blast(own, body);
        }
    }

    /// The rule itself says how the ki blasts are fired (0x140070a50).
    fn vary_ki_blast(&mut self, (ints, floats): ([i32; 2], [f32; 3]), body: &mut Body) {
        if ints == [-1; 2] && floats[..2] == [-1.0; 2] {
            return;
        }
        let memory = &mut self.memory;
        let time = match ints[1] {
            -1 => body.random(500) as f32,
            0 => {
                memory.ints[0] = 5;
                10.0
            }
            time => time as f32,
        };
        memory.floats[0] = time;
        memory.floats[1] = time;
        memory.steers_blast = true;
        match floats[0] as i32 {
            -1 => memory.ints[1] = 6 + body.random(4),
            0 => memory.ints[1] = 8,
            1 => memory.ints[1] = 9,
            2 => memory.ints[1] = 6,
            3 => memory.ints[1] = 7,
            4 => memory.steers_blast = false,
            _ => {}
        }
        memory.holds_blast = false;
        let mut kind = floats[1] as i32;
        if kind == -1 {
            kind = body.random(2);
            memory.varies_blast = true;
        }
        match kind {
            0 if memory.steers_blast => memory.step = skill::TAP_STEER,
            0 => memory.step = skill::TAP,
            1 => {
                memory.holds_blast = true;
                memory.step = if memory.steers_blast {
                    skill::HOLD_STEER
                } else {
                    skill::HOLD
                };
            }
            _ => {}
        }
    }

    /// Attacks need nothing between the fighter and its target.
    fn is_walled_off(&self, new: &Order, body: &Body) -> bool {
        let needs_way = matches!(new.order, 7 | 14..=19 | 49 | 65..=73 | 96 | 104)
            || (matches!(new.order, 8..=13) && new.ints[1] != 1);
        let Some(target) = body.target.filter(|_| needs_way) else {
            return false;
        };
        let eyes = body.own_feet() + glam::Vec3::Y * EYES;
        let goal = body.feet(target) + glam::Vec3::Y * EYES;
        let hit = body.world.terrain.ray_hits(eyes, goal, |_| true);
        hit.first()
            .is_some_and(|hit| goal.distance(eyes) - hit.point.distance(eyes) > WALL_DISTANCE)
    }
}

/// States in which a hit has ended whatever the fighter wanted.
fn is_struck(state: MobStateId) -> bool {
    use MobStateId::*;
    matches!(
        state,
        Bound
            | Down
            | Wakeup
            | DownRecovery
            | Damage
            | DamageAir
            | DamageGuard
            | GuardBreak
            | YorokeDamage
            | FloatDown
            | BlowDown
            | SpinDown
            | WallDown
            | KuzureDown
            | LockSkillDamage
    )
}

/// `BattleAI::IsSkillUnusable` (0x14006f8e0): the slot is empty.
fn lacks_skill(order: i32, body: &Body) -> bool {
    skill::slot_of(order).is_some_and(|slot| body.skill(body.me, slot).is_none())
}

impl Body<'_> {
    /// One of these by weight.
    fn draw<'r, T>(&mut self, found: &'r [(T, i32)]) -> Option<&'r T> {
        let total: i32 = found.iter().map(|(_, weight)| weight).sum();
        let first = &found.first()?.0;
        let drawn = self.random(100);
        let mut left = (drawn as f32 * total as f32 * 0.01) as i32;
        for (rule, weight) in found {
            left -= weight;
            if left < 0 {
                return Some(rule);
            }
        }
        Some(first)
    }
}

impl Checksum for Behavior {
    fn checksum(&self, h: &mut StateHasher) {
        match self {
            Self::Footwork => 0u8.checksum(h),
            Self::Attack(b) => {
                1u8.checksum(h);
                b.checksum(h);
            }
            Self::Combo(b) => {
                2u8.checksum(h);
                b.checksum(h);
            }
            Self::Move(b) => {
                3u8.checksum(h);
                b.checksum(h);
            }
            Self::Skill(b) => {
                4u8.checksum(h);
                b.checksum(h);
            }
        }
    }
}
