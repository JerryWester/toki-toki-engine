//! Getting around: towards the target, aside, up and down, and dashes that end
//! in an attack (`AIBehaviorMove`).

use glam::Vec3;

use super::Body;
use super::choice::{EYES, Outcome};
use super::memory::{Memory, Order};
use crate::checksum::{Checksum, StateHasher};
use crate::input::buttons::{ASCEND, BOOST, DESCEND, HEAVY, LIGHT};
use crate::mob_state::{MobStateId, classify_relative_dir4};

/// How far ahead the fighter looks for walls (0x141494d80 `+0x9c`).
const REACH: f32 = 0.5;
/// Percent of the moves with speed 0 and 1 (`+0xa4`, `+0xa8`).
const SPEEDS: [i32; 2] = [40, 40];

const HEIGHTS: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Move {
    has_dashed: bool,
    is_reversed: bool,
    /// The step of what has several, or the ticks at a wall.
    step: i32,
    /// The step of [`Self::approach`].
    phase: i32,
    /// How far each of the last ticks went up or down, and the place of the
    /// next one. While approaching: ticks without getting higher.
    index: usize,
    height: f32,
    heights: [f32; HEIGHTS],
    /// The target took its last hit from this fighter.
    has_hit: bool,
    frames: u32,
    /// Its feet, this tick and the one before.
    place: Vec3,
    last_place: Vec3,
    /// The marker of the stage that it goes to.
    marker: Option<Vec3>,
    /// Looks for the way from the goal, and how long it has done so.
    from_goal: bool,
    since: u32,
}

/// Ticks until it looks for the way from the other end: 12 of what the game
/// takes for seconds are 24.
const OTHER_END: u32 = 24 * 60;

impl Default for Move {
    fn default() -> Self {
        Self {
            has_dashed: false,
            is_reversed: false,
            step: 0,
            phase: 0,
            index: 0,
            height: 0.0,
            heights: [0.0; HEIGHTS],
            has_hit: false,
            frames: 0,
            place: Vec3::ZERO,
            last_place: Vec3::ZERO,
            marker: None,
            from_goal: true,
            since: 0,
        }
    }
}

/// To the right of this way, on the ground.
pub(super) fn aside(way: Vec3) -> Vec3 {
    let way = way.normalize_or_zero();
    if way.y.abs() < 0.99 {
        let aside = way.cross(Vec3::Y);
        Vec3::new(aside.x, 0.0, aside.z).normalize_or_zero()
    } else {
        Vec3::X
    }
}

impl Move {
    pub fn update(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        const DASH_AND_ORDER: i32 = 0x1d;
        const DASH_AND_ATTACK: i32 = 0x59;
        if body.state().is_damage_state() {
            return Outcome::Over;
        }
        let ends_later = matches!(m.order, DASH_AND_ORDER | DASH_AND_ATTACK);
        if !ends_later {
            m.finish_order();
        }
        self.last_place = std::mem::replace(&mut self.place, body.own_feet());
        let has_target = body.target.is_some();
        let outcome = match m.order {
            0x03 => self.approach(m, body, false),
            0x63 => self.approach(m, body, true),
            0x65 => self.change_height(m, body, ASCEND),
            0x66 => self.change_height(m, body, DESCEND),
            _ if !has_target => return Outcome::Over,
            0x15 => self.circle(m, body),
            DASH_AND_ORDER => self.dash_and_order(m, body),
            0x1f => self.dash_aside(m, body),
            0x31 => match_height(m, body),
            DASH_AND_ATTACK => self.dash_and_attack(m, body),
            0x1c => {
                let is_in_range = m.ints[1] < 0 || m.range >= m.ints[1];
                if is_in_range {
                    return Outcome::Over;
                }
                self.go_to_marker(m, body, true)
            }
            _ => Outcome::Over,
        };
        if ends_later {
            m.remove_number();
            let has_ended = match outcome {
                Outcome::Over => true,
                Outcome::UntilIdle => m.time != 0.0 && body.is_free() && !m.is_settling(body),
                _ => false,
            };
            if has_ended {
                m.add_number(m.adds);
            }
        }
        outcome
    }

    /// Orders 3 and 99: to the target, or to the first enemy.
    fn approach(&mut self, m: &mut Memory, body: &mut Body, to_enemy: bool) -> Outcome {
        const LONGEST: f32 = 2000.0;
        const PATIENCE: i32 = 30;
        let target = if to_enemy {
            body.first_enemy()
        } else {
            body.target
        };
        let range = if to_enemy { m.enemy_range } else { m.range };
        let mut is_near = target.is_none();
        match m.ints[1] {
            5.. => m.ints[1] = 2,
            wanted if wanted < 0 => is_near |= range == 0,
            wanted => is_near |= range <= wanted.min(3) || wanted == 4,
        }
        match self.phase {
            0 => {
                if can_dash_from(body.state()) && is_near {
                    if m.floats[0] < 0.0 {
                        self.phase = 2;
                    } else if body.can_cancel(&[0x100]) {
                        let mut buttons = BOOST;
                        match m.floats[0].round() as i32 {
                            0 => {
                                self.phase = 2;
                                buttons |= LIGHT;
                            }
                            1 => {
                                self.phase = 1;
                                buttons |= HEAVY;
                                m.elapsed = 0.0;
                            }
                            _ => {}
                        }
                        body.press(buttons);
                    }
                }
                let goal = target.map_or(m.goal, |t| body.feet(t));
                let Some(goal) = body.way_toward(goal, self.from_goal) else {
                    return Outcome::Over;
                };
                m.elapsed += 1.0;
                if m.elapsed > LONGEST {
                    return Outcome::Over;
                }
                self.since += 1;
                if self.since >= OTHER_END {
                    self.from_goal = false;
                    self.since = 0;
                }
                let way = goal - body.own_feet();
                let mut buttons = self.climb(way.y, body);
                if way.normalize_or_zero().y.abs() > 0.75 {
                    body.press(buttons);
                    return Outcome::Running;
                }
                m.ints[0] = choose_speed(m.ints[0], body);
                buttons |= self.dash_button(m.ints[0]);
                body.tilt(way);
                body.press(buttons);
                let eyes = body.own_feet() + Vec3::Y * EYES;
                if body.is_blocked(eyes, eyes + m.way * REACH) {
                    self.step += 1;
                    if self.step >= PATIENCE {
                        // Goes to a marker of the stage first.
                        self.phase = 3;
                        m.elapsed = 0.0;
                        m.ints[0] = 3;
                        return Outcome::Running;
                    }
                } else {
                    self.step = 0;
                }
            }
            1 => {
                if m.floats[1] > 0.9 {
                    self.has_hit |= target.is_some_and(|t| body.hit_last(t));
                    self.frames += 1;
                    if self.has_hit && self.frames.is_multiple_of(2) {
                        body.press(ASCEND);
                    }
                    m.elapsed += 1.0;
                    if m.elapsed >= 30.0 {
                        self.phase = 2;
                    }
                } else {
                    self.phase = 2;
                }
            }
            3 if !is_near => self.phase = 4,
            4 if !is_near => return self.go_to_marker(m, body, false),
            _ => return Outcome::Over,
        }
        Outcome::Running
    }

    /// To the farthest of the stage's markers for this, or because something
    /// is in the way to the nearest.
    fn go_to_marker(&mut self, m: &mut Memory, body: &mut Body, farthest: bool) -> Outcome {
        const SLOW: f32 = 0.5;
        const LONGEST: f32 = 180.0;
        let feet = body.own_feet();
        let marker = *self.marker.get_or_insert_with(|| {
            let markers = body.world.ai_markers.iter().copied();
            let nearer = |a: &Vec3, b: &Vec3| a.distance(feet).total_cmp(&b.distance(feet));
            let found = if farthest {
                markers.max_by(nearer)
            } else {
                markers.min_by(nearer)
            };
            found.unwrap_or(Vec3::ZERO)
        });
        let Some(next) = body.way_toward(marker, self.from_goal) else {
            return Outcome::Over;
        };
        self.since += 1;
        if self.since >= OTHER_END {
            self.from_goal = !self.from_goal;
            self.since = 0;
        }
        let way = next - feet;
        body.tilt(way);
        if farthest {
            let eyes = feet + Vec3::Y * EYES;
            if body.is_blocked(eyes, eyes + way.normalize_or_zero() * REACH) {
                return Outcome::Over;
            }
        } else if self.place.distance(self.last_place) < SLOW {
            m.elapsed += 1.0;
            if m.elapsed >= LONGEST {
                return Outcome::Over;
            }
        } else {
            m.elapsed = 0.0;
        }
        let climb = if marker.y > feet.y { ASCEND } else { DESCEND };
        let speed = choose_speed(m.ints[0], body);
        let dash = self.dash_button(speed);
        body.press(climb | dash);
        Outcome::Running
    }

    /// Flies up or down to the goal, and lets go for a moment if that does
    /// not get it anywhere.
    fn climb(&mut self, up: f32, body: &mut Body) -> u32 {
        const STUCK: usize = 30;
        if up.abs() <= 1.0 {
            return 0;
        }
        let height = body.own_feet().y;
        self.index = if height == self.height {
            self.index + 1
        } else {
            0
        };
        if self.index > STUCK {
            body.press(0);
            self.index = 0;
        }
        self.height = height;
        if up > 0.0 { ASCEND } else { DESCEND }
    }

    /// Speed 2 taps the button, 3 leaves it alone.
    fn dash_button(&mut self, speed: i32) -> u32 {
        match speed {
            2 => {
                self.has_dashed = !self.has_dashed;
                if self.has_dashed { BOOST } else { 0 }
            }
            3 => 0,
            _ => BOOST,
        }
    }

    /// The way of a dash: 0 and 1 are the sides, 2 forward and 3 back.
    fn dash_way(&mut self, m: &mut Memory, body: &mut Body) -> Vec3 {
        if m.time == 0.0 {
            if m.ints[0] < 0 {
                m.ints[0] = body.random(2);
            }
            self.is_reversed = matches!(m.ints[0], 0 | 3);
        }
        let way = if m.ints[0] < 2 { aside(m.way) } else { m.way };
        if self.is_reversed { -way } else { way }
    }

    fn dash_aside(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        m.limit = m.ints[1] as f32;
        let way = self.dash_way(m, body);
        let eyes = body.own_feet() + Vec3::Y * EYES;
        if body.is_blocked(eyes, eyes + way * REACH) {
            return Outcome::Over;
        }
        body.tilt(Vec3::new(way.x, 0.0, way.z).normalize_or_zero());
        body.press(BOOST);
        Outcome::Running
    }

    /// Order 29: a step, and then a combo.
    fn dash_and_order(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        const ORDERS: [i32; 10] = [104, 65, 66, 67, 68, 69, 70, 71, 72, 73];
        let way = self.dash_way(m, body);
        if self.step == 0 {
            if !body.is_free() && !body.is_interrupting() {
                return Outcome::Running;
            }
            self.step = 1;
        }
        match self.step {
            1 => {
                let eyes = body.own_feet() + Vec3::Y * EYES;
                if body.is_blocked(eyes, eyes + way * REACH) {
                    if body.is_blocked(eyes, eyes - way * REACH) {
                        return Outcome::Over;
                    }
                    self.is_reversed = !self.is_reversed;
                }
                // It chooses the side again on the first tick.
                self.dash_aside(m, body);
                self.step += 1;
            }
            2 => {
                body.press(BOOST);
                self.step += 1;
            }
            3 => {
                m.elapsed += 1.0;
                if m.elapsed <= m.floats[1] {
                    return Outcome::Running;
                }
                let order = usize::try_from(m.ints[1]).ok().and_then(|i| ORDERS.get(i));
                let Some(&order) = order.filter(|_| m.floats[0] != -1.0) else {
                    self.step += 1;
                    return Outcome::UntilIdle;
                };
                // How many blows.
                let count = match m.floats[0] {
                    -2.0 => -1,
                    0.0 => 1,
                    count => count as i32,
                };
                m.follow_up = Some(Order {
                    order,
                    ints: [count, 0],
                    limit: 500.0,
                    adds: m.adds,
                    removes: m.removes,
                    is_single: m.floats[0] == 0.0,
                    ..Order::default()
                });
                return Outcome::FollowUp;
            }
            _ => {
                m.is_done = true;
                return Outcome::UntilIdle;
            }
        }
        Outcome::Running
    }

    /// Order 89: a dash, a jump out of it, and a blow.
    fn dash_and_attack(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        let way = self.dash_way(m, body);
        if self.step == 0 {
            if !body.is_free() && !body.is_interrupting() {
                return Outcome::Running;
            }
            self.step = 1;
        }
        match self.step {
            1 => {
                let eyes = body.own_feet() + Vec3::Y * EYES;
                if body.is_blocked(eyes, eyes + way * REACH) {
                    return Outcome::Over;
                }
                body.tilt(way);
                body.press(BOOST);
                self.step += 1;
            }
            2 => {
                body.tilt(way);
                let least = if m.floats[0] < 0.0 { 15.0 } else { m.floats[0] };
                if m.time < least {
                    return Outcome::Running;
                }
                if body.state() == MobStateId::BoostDash {
                    body.press(ASCEND);
                    self.step += 1;
                } else {
                    self.step += 2;
                }
            }
            3 => {
                m.elapsed += 1.0;
                if m.elapsed <= m.floats[1] {
                    return Outcome::Running;
                }
                match m.ints[1] {
                    0 => body.press(LIGHT),
                    1 => body.press(HEAVY),
                    _ => {}
                }
                self.step += 1;
            }
            _ => {
                m.is_done = true;
                return Outcome::UntilIdle;
            }
        }
        Outcome::Running
    }

    /// Order 21: near the target, around to its front.
    fn circle(&mut self, m: &mut Memory, body: &mut Body) -> Outcome {
        m.limit = m.ints[0] as f32;
        m.ints[1] = 1;
        if self.approach(m, body, false) != Outcome::Over {
            return Outcome::Running;
        }
        let facing = body.target().map(|t| t.facing);
        if facing.is_none_or(|facing| classify_relative_dir4(facing, m.way) == 0) {
            return Outcome::Over;
        }
        body.tilt(aside(m.way));
        Outcome::Running
    }

    fn change_height(&mut self, m: &mut Memory, body: &mut Body, button: u32) -> Outcome {
        const STILL: f32 = 0.02;
        if self.step == 0 {
            for (i, height) in self.heights.iter_mut().enumerate() {
                *height = i as f32;
            }
            self.index = 0;
            self.note_height(body);
            m.elapsed = 0.0;
            if m.floats[0] < 0.0 {
                m.floats[0] = 30.0;
            }
            self.step = 1;
        }
        if self.step != 1 {
            return Outcome::Over;
        }
        body.press(button);
        let sum: f32 = self.heights.iter().sum();
        if sum / (HEIGHTS as f32) < STILL {
            return Outcome::Over;
        }
        self.note_height(body);
        m.elapsed += 1.0;
        if m.elapsed > m.floats[0] {
            m.elapsed = 0.0;
            self.step = 2;
        }
        Outcome::Running
    }

    fn note_height(&mut self, body: &Body) {
        let height = body.own_feet().y;
        self.heights[self.index] = (self.height - height).abs();
        self.height = height;
        self.index = (self.index + 1) % HEIGHTS;
    }
}

/// Order 49: up or down to the height of the target.
fn match_height(m: &Memory, body: &mut Body) -> Outcome {
    let near = if m.ints[0] < 0 { 0.5 } else { m.ints[0] as f32 };
    let up = m.goal.y - body.own_feet().y;
    if up.abs() < near {
        return Outcome::Over;
    }
    let state = body.state();
    if up > 0.0 {
        if !matches!(state, MobStateId::Jump | MobStateId::Rise) {
            body.press(0);
        }
        body.press(ASCEND);
        if !m.can_go_up {
            return Outcome::Over;
        }
    } else {
        if state != MobStateId::Fall {
            body.press(0);
            if !m.can_go_down {
                return Outcome::Over;
            }
        }
        body.press(DESCEND);
    }
    Outcome::Running
}

fn can_dash_from(state: MobStateId) -> bool {
    use MobStateId::*;
    matches!(state, Fw | Run | BoostDash | ShootingFw)
}

/// How it gets there if the rule leaves it open: 0 and 1 dash, 2 taps.
fn choose_speed(speed: i32, body: &mut Body) -> i32 {
    if speed != -1 {
        return speed;
    }
    match body.random(100) {
        n if n < SPEEDS[0] => 0,
        n if n < SPEEDS[0] + SPEEDS[1] => 1,
        _ => 2,
    }
}

/// The way that [`Move::go_to_marker`] goes on its first tick.
#[cfg(test)]
pub(super) fn way_to_marker(m: &mut Memory, body: &mut Body, farthest: bool) -> Vec3 {
    let mut moves = Move::default();
    assert_eq!(moves.go_to_marker(m, body, farthest), Outcome::Running);
    moves.marker.expect("it has chosen one") - body.own_feet()
}

impl Checksum for Move {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            has_dashed,
            is_reversed,
            step,
            phase,
            index,
            height,
            heights,
            has_hit,
            frames,
            place,
            last_place,
            marker,
            from_goal,
            since,
        } = self;
        has_dashed.checksum(h);
        is_reversed.checksum(h);
        step.checksum(h);
        phase.checksum(h);
        index.checksum(h);
        height.checksum(h);
        heights[..].checksum(h);
        has_hit.checksum(h);
        frames.checksum(h);
        place.checksum(h);
        last_place.checksum(h);
        marker.checksum(h);
        from_goal.checksum(h);
        since.checksum(h);
    }
}
