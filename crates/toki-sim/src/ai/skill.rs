//! Skills, and ki blasts: pressing, holding or tapping their buttons, and
//! steering them (`AIBehaviorSpecial`).

use glam::Vec3;

use super::Body;
use super::choice::Outcome;
use super::memory::Memory;
use crate::checksum::{Checksum, StateHasher};
use crate::command::BcmSlot;
use crate::mob_state::MobStateId;

/// The order for ki blasts, and the slot they are in.
pub(super) const KI_BLAST: i32 = 0x60;
const KI_BLAST_SLOT: usize = 7;

/// The steps of a script (`m_special184`).
const STOP: i32 = -1;
const ASK: i32 = 0;
const END: i32 = 1;
pub(super) const PRESS: i32 = 2;
pub(super) const HOLD: i32 = 3;
const HOLD_AFTER: i32 = 4;
pub(super) const TAP: i32 = 5;
pub(super) const TAP_STEER: i32 = 6;
const STEER: i32 = 7;
const SET_SECTION: i32 = 8;
const SET_TABLE: i32 = 9;
const TAP_STEER_BETWEEN: i32 = 10;
pub(super) const HOLD_STEER: i32 = 11;

/// `BcmDirBit` masks of the fixed directions (`kDirections`).
const DIRECTIONS: [u32; 6] = [0x31, 0x52, 0x94, 0x118, 0x19c, 0x73];
/// The direction a rule leaves open, and the last fixed one.
const ANY: i32 = -1;
const LAST_FIXED: i32 = 5;
const STICK: i32 = 10;
const STICK_2: i32 = 11;

/// The skill slot of an order (`GetSkillSlot`).
pub(super) fn slot_of(order: i32) -> Option<usize> {
    match order {
        8..=13 => Some((order - 8) as usize),
        5 => Some(6),
        KI_BLAST => Some(KI_BLAST_SLOT),
        _ => None,
    }
}

/// The order for a super or ultimate.
pub(super) fn order_of(slot: usize) -> i32 {
    8 + slot as i32
}

/// The buttons of a skill (0x14008d730), as the AI presses them.
pub(super) fn buttons_of(order: i32) -> Option<u32> {
    match order {
        8 => Some(0x7_0111),
        9 => Some(0x7_0212),
        10 => Some(0x7_0414),
        11 => Some(0x87_0810),
        12 => Some(0x7_1031),
        13 => Some(0x7_2032),
        KI_BLAST => Some(0x4),
        5 => Some(0x87_8030),
        118 => Some(0x7_4034),
        _ => None,
    }
}

/// For the orders that take any super or ultimate of a kind: one that can be
/// used now, or none (0x1400753b0).
pub(super) fn draw_slot(order: i32, range: i32, body: &mut Body) -> Option<Option<usize>> {
    /// Used only by order 81.
    const ANY_TIME: u16 = 0x100;
    let slots = match order {
        74..=81 | 97 => 0..4,
        82..=86 => 4..6,
        _ => return None,
    };
    // The ranges it has to be meant for, and what it is.
    let (ranges, kind) = match order {
        74..=77 => (1 << (order - 74), Some(0)),
        82..=85 => (1 << (order - 82), Some(0)),
        78 | 86 => (0, Some(3)),
        79 => (0, Some(2)),
        80 => (0, Some(1)),
        97 => (0, Some(4)),
        _ => (ANY_TIME | 1 << range, None),
    };
    let fits: Vec<usize> = slots
        .filter(|&slot| {
            body.skill(body.me, slot).is_some_and(|skill| {
                skill.ai_side != 1
                    && skill.ai_ranges & ranges == ranges
                    && kind.is_none_or(|kind| skill.ai_kind == kind)
            }) && body.can_use(slot, range)
        })
        .collect();
    if fits.is_empty() {
        return Some(None);
    }
    Some(Some(fits[body.random(fits.len() as i32) as usize]))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Start,
    /// Until the fighter is in the skill.
    Wait,
    Act,
    End,
}

/// How the stick moves while the buttons are worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Steering {
    None,
    Always,
    /// In another direction on every tick, and not with the button.
    Between,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Skill {
    phase: Phase,
    taps: i32,
    has_started: bool,
    has_acted: bool,
    is_finished: bool,
    stick: Vec3,
    /// Frames since the ki blast button was last let go.
    held: f32,
    /// When it may change between holding and tapping.
    next: f32,
    is_released: bool,
}

impl Skill {
    pub fn update(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        let is_acting = is_in_skill(body);
        if self.has_started {
            self.has_acted |= is_acting;
            if slot_of(m.order) != Some(KI_BLAST_SLOT) && m.step != HOLD {
                let has_ended = self.has_acted && !is_acting;
                let is_over = is_acting && body.fighter().mob_action.is_current_anim_finished();
                if has_ended || is_over {
                    return Outcome::Abort;
                }
            }
        }
        if self.is_finished {
            if m.order == KI_BLAST {
                body.world.fighters[body.me].command.clear_input_ring();
            }
            if m.skill_after_combo {
                return Outcome::UntilIdleClear;
            }
            m.is_done = true;
            return Outcome::UntilIdle;
        }
        m.remove_number();
        if body.state().is_damage_state() && self.has_started {
            m.step = END;
            m.is_done = false;
        }
        match m.step {
            ASK => return Outcome::Script,
            END => return Outcome::Over,
            STOP => return Outcome::Abort,
            PRESS => {
                if !body.fighter().damage.in_hitstop {
                    if self.reaches(m, body) {
                        self.press(m, body);
                        let buttons = buttons_of(m.order).unwrap_or(0);
                        m.hold.start(buttons, -1.0, m.floats[2]);
                    }
                    self.is_finished = true;
                }
            }
            HOLD | HOLD_AFTER | HOLD_STEER => self.is_finished = self.hold(m, body),
            TAP | TAP_STEER | TAP_STEER_BETWEEN => self.is_finished = self.tap(m, body),
            STEER => self.is_finished = self.steer(m, body),
            SET_SECTION => {
                m.script.0 = m.ints[0].max(0);
                self.is_finished = true;
            }
            SET_TABLE => {
                m.script.1 = m.ints[0].max(0);
                self.is_finished = true;
            }
            _ => {}
        }
        if self.phase == Phase::End {
            m.time = 0.0;
        }
        if self.is_finished {
            m.step = STOP;
            m.finish_order();
            if m.skill_after_combo {
                return Outcome::UntilIdleClear;
            }
            return Outcome::UntilIdle;
        }
        Outcome::Running
    }

    fn reaches(&self, m: &Memory, body: &Body) -> bool {
        slot_of(m.order).is_some_and(|slot| body.reaches(slot, m.range))
    }

    fn press(&mut self, m: &Memory, body: &mut Body) {
        body.press(buttons_of(m.order).unwrap_or(0));
        self.has_started = true;
    }

    /// The first tick of holding or tapping. True if the skill is no use.
    fn start(&mut self, steers: bool, m: &mut Memory, body: &mut Body) -> bool {
        let mut way = m.ints[1].clamp(ANY, STICK_2);
        if steers {
            if way == ANY {
                way = body.random(4);
            }
            if way == STICK {
                self.stick = random_way(body);
            }
        }
        m.ints[1] = way;
        if !self.reaches(m, body) {
            return true;
        }
        self.press(m, body);
        false
    }

    /// Goes on once the skill has begun. True if that never happened.
    fn wait(&mut self, m: &mut Memory, body: &Body) -> bool {
        const LONGEST: f32 = 20.0;
        m.elapsed += 1.0;
        let is_ready = body.state() == MobStateId::Skill || slot_of(m.order) == Some(KI_BLAST_SLOT);
        if is_ready {
            self.phase = Phase::Act;
            m.elapsed = 0.0;
        }
        !is_ready && m.elapsed > LONGEST
    }

    /// Ki blasts change between tapping and holding at random.
    fn may_change(&self, m: &Memory) -> bool {
        m.order == KI_BLAST && m.elapsed < m.floats[0] && m.varies_blast
    }

    /// `AIBehaviorSpecial::Tap`: presses the button every few ticks. True when
    /// it is done.
    fn tap(&mut self, m: &mut Memory, body: &mut Body) -> bool {
        let steering = match m.step {
            TAP_STEER => Steering::Always,
            TAP_STEER_BETWEEN => Steering::Between,
            _ => Steering::None,
        };
        match self.phase {
            Phase::Start => {
                m.elapsed = 0.0;
                if m.ints[0] <= 2 {
                    m.ints[0] = 3;
                }
                self.next = (m.ints[0] + body.random(tap_frames(body))) as f32;
                if self.start(steering == Steering::Always, m, body) {
                    return true;
                }
                self.phase = Phase::Wait;
            }
            Phase::Wait => return self.wait(m, body),
            Phase::Act => {
                m.elapsed += 1.0;
                if self.may_change(m) && m.elapsed > self.next {
                    if body.state() != MobStateId::Skill {
                        if body.random(2) == 1 {
                            m.holds_blast = true;
                            m.step = if m.steers_blast { HOLD_STEER } else { HOLD };
                        } else {
                            let wait = m.ints[0] + body.random(tap_frames(body));
                            self.next = m.elapsed + wait as f32;
                        }
                    }
                    return false;
                }
                let mut buttons = 0;
                let mut tilts = true;
                if self.taps % m.ints[0].max(1) != 0 && m.elapsed < m.floats[0] {
                    buttons = buttons_of(m.order).unwrap_or(0);
                    tilts = steering != Steering::Between;
                }
                self.taps += 1;
                let tilts = tilts && m.elapsed < m.floats[1];
                self.work(buttons, steering, tilts, m, body);
                if m.elapsed >= m.floats[0] {
                    self.finish(m);
                }
            }
            Phase::End => {
                const LONGEST: f32 = 100.0;
                if !body.fighter().mob_action.plays_a_loop() {
                    return true;
                }
                m.elapsed += 1.0;
                if m.elapsed >= LONGEST {
                    body.press(buttons_of(m.order).unwrap_or(0));
                    return true;
                }
            }
        }
        false
    }

    /// `AIBehaviorSpecial::Hold`: keeps the buttons down.
    fn hold(&mut self, m: &mut Memory, body: &mut Body) -> bool {
        let steering = match m.step {
            HOLD_STEER => Steering::Always,
            _ => Steering::None,
        };
        match self.phase {
            Phase::Start => {
                m.elapsed = 0.0;
                self.next = 0.0;
                if self.start(steering == Steering::Always, m, body) {
                    return true;
                }
                self.phase = Phase::Act;
                if m.step == HOLD_AFTER {
                    let buttons = buttons_of(m.order).unwrap_or(0);
                    m.hold.start(buttons, m.floats[0], m.floats[2]);
                    return true;
                }
            }
            Phase::Wait | Phase::Act => {
                if self.phase == Phase::Wait {
                    if self.wait(m, body) {
                        return true;
                    }
                    if self.phase == Phase::Wait {
                        return false;
                    }
                }
                m.elapsed += 1.0;
                if self.may_change(m) && self.is_released {
                    if m.elapsed > self.next {
                        if body.random(2) == 1 {
                            let wait = m.ints[0] + body.random(tap_frames(body));
                            self.next = m.elapsed + wait as f32;
                            m.step = if m.steers_blast { TAP_STEER } else { TAP };
                        }
                        self.is_released = false;
                    }
                    return false;
                }
                let mut buttons = buttons_of(m.order).unwrap_or(0);
                if m.holds_blast {
                    // Lets go now and then, which fires.
                    if self.held > 30.0 {
                        self.held = 0.0;
                        buttons = 0;
                        self.is_released = true;
                        self.next = m.elapsed + 90.0;
                    }
                    if body.state() != MobStateId::Skill {
                        self.held += 1.0;
                    }
                }
                let tilts = m.elapsed < m.floats[1];
                self.work(buttons, steering, tilts, m, body);
                if m.elapsed >= m.floats[0] {
                    self.finish(m);
                }
            }
            Phase::End => return true,
        }
        false
    }

    /// `AIBehaviorSpecial::Steer`: one press with the stick somewhere.
    fn steer(&mut self, m: &mut Memory, body: &mut Body) -> bool {
        if self.phase == Phase::End {
            let buttons = buttons_of(m.order).unwrap_or(0);
            m.hold.start(buttons, -1.0, m.floats[2]);
            return true;
        }
        if self.phase == Phase::Start {
            m.elapsed = 0.0;
            m.ints[0] = m.ints[0].clamp(ANY, STICK_2);
            if !self.reaches(m, body) {
                return true;
            }
            self.has_started = true;
            self.phase = Phase::Act;
        }
        let buttons = buttons_of(m.order).unwrap_or(0);
        let direction = m.ints[0];
        let way = match direction {
            STICK | STICK_2 => Some(Vec3::new(body.share(), 0.0, body.share())),
            // The sides, by swapping both axes.
            8 | 9 => {
                let way = way_of(if direction == 8 { 7 } else { 6 }, m, body);
                Some(Vec3::new(way.z, 0.0, way.x))
            }
            6 | 7 => Some(way_of(direction, m, body)),
            _ => None,
        };
        match way {
            Some(way) if can_press(m, body) => {
                body.press(buttons);
                body.tilt(way);
            }
            Some(_) => {}
            None => {
                let index = match direction {
                    ANY => body.random(4),
                    fixed => fixed,
                };
                if can_press(m, body) {
                    body.press_toward(buttons, DIRECTIONS[index as usize]);
                }
            }
        }
        m.elapsed += 1.0;
        if m.elapsed >= m.floats[0] {
            self.phase = Phase::End;
        }
        false
    }

    fn finish(&mut self, m: &mut Memory) {
        m.elapsed = 0.0;
        self.phase = Phase::End;
        let buttons = buttons_of(m.order).unwrap_or(0);
        m.hold.start(buttons, -1.0, m.floats[2]);
        m.holds_blast = false;
        m.steers_blast = false;
        m.varies_blast = false;
        self.is_released = false;
    }

    /// Presses these and moves the stick.
    fn work(&mut self, buttons: u32, steering: Steering, tilts: bool, m: &Memory, body: &mut Body) {
        let direction = m.ints[1];
        let may_press = can_press(m, body);
        if steering == Steering::None {
            if may_press {
                body.press(buttons);
            }
            return;
        }
        if direction <= LAST_FIXED {
            let index = match direction {
                ANY => body.random(4),
                fixed => fixed,
            };
            if may_press {
                let dir = if tilts { DIRECTIONS[index as usize] } else { 0 };
                body.press_toward(buttons, dir);
            }
            return;
        }
        let way = match direction {
            STICK | STICK_2 => {
                if steering == Steering::Between {
                    self.stick = random_way(body);
                }
                self.stick
            }
            _ => way_of(direction, m, body).normalize_or_zero(),
        };
        if may_press {
            body.press(buttons);
            if tilts {
                body.tilt(way);
            }
        }
    }
}

/// 6 to the target, 7 away from it, 8 and 9 the sides.
fn way_of(direction: i32, m: &Memory, body: &Body) -> Vec3 {
    let to_goal = m.goal - body.own_feet();
    let level = Vec3::new(to_goal.x, 0.0, to_goal.z).normalize_or_zero();
    match direction {
        6 => to_goal,
        7 => -to_goal,
        8 => (-level).cross(Vec3::Y),
        _ => level.cross(Vec3::Y),
    }
}

fn random_way(body: &mut Body) -> Vec3 {
    let mut axis = || (body.share() - 0.5) * 2.0;
    Vec3::new(axis(), 0.0, axis()).normalize_or_zero()
}

fn is_in_skill(body: &Body) -> bool {
    matches!(body.state(), MobStateId::Skill | MobStateId::LockSkill)
}

/// How long the ki blasts go on after a tap (`GetTapFrames`).
fn tap_frames(body: &Body) -> i32 {
    const TAP_LOOP: u16 = 3;
    let bcm = body.fighter().command.bcm();
    let frames = bcm
        .file(BcmSlot::Skill(KI_BLAST_SLOT as u8))
        .and_then(|file| {
            file.children_of(0)
                .filter_map(|e| file.children_of(e.index).next())
                .find(|e| e.loop_mode == TAP_LOOP)
        });
    frames.map_or(1, |e| i32::from(e.max_loop_frames).max(1))
}

/// `AIBehaviorSpecial::CanPress`.
fn can_press(m: &Memory, body: &Body) -> bool {
    let f = body.fighter();
    if f.state.id != MobStateId::Skill || body.can_cancel(&[0x1, 0x2, 0x200, 0x400, 0x10_0000]) {
        return true;
    }
    let is_ki_blast = slot_of(m.order) == Some(KI_BLAST_SLOT);
    (is_ki_blast && f.mob_action.hold_loop_start().is_some())
        || (f.mob_action.end_frame() >> 16) as f32 >= m.time
}

impl Checksum for Skill {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            phase,
            taps,
            has_started,
            has_acted,
            is_finished,
            stick,
            held,
            next,
            is_released,
        } = self;
        (*phase as u8).checksum(h);
        taps.checksum(h);
        has_started.checksum(h);
        has_acted.checksum(h);
        is_finished.checksum(h);
        stick.checksum(h);
        held.checksum(h);
        next.checksum(h);
        is_released.checksum(h);
    }
}
