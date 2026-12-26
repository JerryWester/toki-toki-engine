//! The line of a `0x203` particle node.
//!
//! The decomp has no code for this type yet; this follows `xgcore.dll` itself:
//! 0x18004fe10 (start), 0x180050010 (update), 0x180053b80 (new points), 0x180053bf0 (the
//! first point), 0x180054410 (ages), 0x180054500 (normals) and 0x180053010 (vertices).

use std::collections::VecDeque;

use glam::{Quat, Vec3};
use toki_formats::emp::EmpRibbon;

const ONE: i32 = 0x1_0000;

/// One cross section of the line.
#[derive(Debug, Clone, Copy, Default)]
struct Point {
    /// Frames, 16 bits behind the point.
    age: i32,
    position: Vec3,
    side: Vec3,
    /// Towards the older points and not of length 1.
    tangent: Vec3,
    edges: [Vec3; 2],
    /// Of the two edges. They lean outwards, so that the line looks round.
    normals: [Vec3; 2],
}

/// One end of a piece of the line, as wide as the line is there.
#[derive(Debug, Clone, Copy)]
pub struct Pair {
    pub edges: [Vec3; 2],
    /// Not of length 1 between two points.
    pub normals: [Vec3; 2],
    /// Along the line and not of length 1.
    pub tangent: Vec3,
    /// Place along the line from 0 to 1.
    pub part: f32,
}

/// The places where a node has been, the newest one first.
#[derive(Debug, Clone)]
pub struct Ribbon {
    points: VecDeque<Point>,
    capacity: usize,
    /// In frames.
    point_life: i16,
    /// Time of the node at which it gets the next point.
    next_time: i16,
    /// Points at the end of the life of the node, 0 before that.
    count_at_end: usize,
}

/// Turns `from` to `to`; both are of length 1 or zero. Leaves everything alone when they
/// point in opposite directions, as the game does.
fn shortest_arc(from: Vec3, to: Vec3) -> Quat {
    let half = (from + to).normalize_or_zero();
    let rotation = Quat::from_vec4(from.cross(half).extend(from.dot(half)));
    if rotation.length_squared() > 1e-8 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

impl Point {
    fn set_normals(&mut self) {
        let up = self.tangent.cross(self.side);
        self.normals = [up - self.side, up + self.side].map(Vec3::normalize_or_zero);
    }
}

impl Ribbon {
    /// `random` is the random part of the life of a point, `life` the one of the node.
    pub fn new(data: &EmpRibbon, random: i32, life: i32, looped: bool) -> Self {
        let point_life = (i32::from(data.point_life) + random) as i16;
        let life = if looped {
            i16::MAX
        } else {
            (life >> 16) as i16
        };
        Self {
            points: VecDeque::from([Point::default()]),
            capacity: ((life.min(point_life).max(0) as usize) + 3) & !1,
            point_life,
            next_time: data.interval,
            count_at_end: 0,
        }
    }

    /// `1 / (life - 1)` for the animations: they go on while the last points live.
    pub fn life_step(&self, life: i32) -> i32 {
        let frames = i64::from(life - ONE) + (i64::from(self.point_life) << 16);
        if frames > 0 {
            ((1i64 << 32) / frames) as i32
        } else {
            ONE
        }
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// The node is past its life and the line only gets shorter.
    pub fn ended(&self) -> bool {
        self.count_at_end > 0
    }

    pub fn end(&mut self) {
        if self.count_at_end == 0 {
            self.count_at_end = self.points.len();
        }
    }

    /// The line ends at the first point that is too old.
    pub fn age(&mut self, speed: i32) {
        for point in &mut self.points {
            point.age += speed;
        }
        let limit = i32::from(self.point_life) << 16;
        if let Some(count) = self.points.iter().position(|p| p.age >= limit) {
            self.points.truncate(count);
        }
    }

    /// Makes room for a new first point when it is time for one.
    pub fn add_point(&mut self, data: &EmpRibbon, time: i32) {
        if self.points.len() > 1 && time < i32::from(self.next_time) << 16 {
            return;
        }
        self.points.push_front(Point::default());
        self.points.truncate(self.capacity);
        self.next_time = self.next_time.wrapping_add(data.interval);
    }

    /// Puts the first point where the node is and bends the line there. Below three points
    /// the game keeps the normals that were in its memory before; here they are the right ones.
    pub fn place_head(&mut self, data: &EmpRibbon, position: Vec3, velocity: Vec3) {
        let mut head = Point {
            position,
            ..self.points[0]
        };
        head.age = 0;
        if self.points.len() < 2 {
            head.tangent = -velocity;
            head.side = Vec3::X;
            let direction = velocity.normalize_or_zero();
            if direction != Vec3::ZERO && !direction.abs_diff_eq(Vec3::Y, 1e-6) {
                match data.side {
                    0 => head.side = shortest_arc(Vec3::Y, direction) * Vec3::X,
                    1 => head.side = Vec3::Y.cross(direction).normalize_or_zero(),
                    _ => {}
                }
            }
            head.set_normals();
            self.points[0] = head;
            return;
        }

        let previous = self.points[1];
        head.tangent = previous.position - position;
        head.side = shortest_arc(
            previous.tangent.normalize_or_zero(),
            head.tangent.normalize_or_zero(),
        ) * previous.side;
        head.set_normals();
        self.points[0] = head;

        if self.points.len() > 2 {
            // The second point gets a tangent between the ones of its two neighbours.
            let second = self.points[2].position - previous.position;
            let (near, far) = (head.tangent.length(), second.length());
            let part = if near + far > 0.0 {
                near / (near + far)
            } else {
                0.0
            };
            let tangent = head.tangent.lerp(second, part);
            let turn = shortest_arc(
                previous.tangent.normalize_or_zero(),
                tangent.normalize_or_zero(),
            );
            self.points[1].tangent = tangent;
            self.points[1].side = turn * previous.side;
            self.points[1].set_normals();
            if self.points.len() == 3 {
                self.points[2].tangent = turn.inverse() * self.points[2].tangent;
            }
        }
    }

    /// The rotation of the node turns the line around, but not its normals.
    pub fn turn_head(&mut self, rotation: Quat) {
        self.points[0].side = rotation * self.points[0].side;
    }

    /// `newest` and `oldest` are half as wide as the two ends.
    pub fn set_edges(&mut self, newest: f32, oldest: f32) {
        let count = self.points.len() as f32;
        for (i, point) in self.points.iter_mut().enumerate() {
            let part = i as f32 / count;
            let side = point.side * (newest * (1.0 - part) + oldest * part);
            point.edges = [point.position - side, point.position + side];
        }
    }

    /// Calls `out` for each pair of vertices.
    /// `whole`: the line keeps its look while it gets shorter at the end.
    pub fn for_each_pair(&self, data: &EmpRibbon, whole: bool, mut out: impl FnMut(Pair)) {
        let count = self.points.len();
        if count < 2 {
            return;
        }
        let whole = whole && self.count_at_end > 1;
        let total = if whole { self.count_at_end } else { count };
        let step = 1.0 / (total - 1) as f32;
        let share = 1.0 / data.weights.len().max(1) as f32;
        for i in 0..count - 1 {
            let (a, b) = (&self.points[i], &self.points[i + 1]);
            for (k, w) in data.weights.iter().enumerate() {
                let bend = a.tangent * w[2] + b.tangent * w[3];
                let edges = [0, 1].map(|e| a.edges[e] * w[0] + b.edges[e] * w[1] + bend);
                // Straight between the two points, unlike the edges.
                let between = k as f32 * share;
                out(Pair {
                    edges,
                    normals: [0, 1].map(|e| a.normals[e].lerp(b.normals[e], between)),
                    tangent: a.tangent.lerp(b.tangent, between),
                    part: (i as f32 + between) * step,
                });
            }
        }
        let last = if whole {
            (count - 1) as f32 * step
        } else {
            1.0
        };
        let end = &self.points[count - 1];
        out(Pair {
            edges: end.edges,
            normals: end.normals,
            tangent: end.tangent,
            part: last,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> EmpRibbon {
        EmpRibbon {
            point_life: 4,
            point_life_random: 0,
            interval: 1,
            side: 0,
            weights: vec![[1.0, 0.0, 0.0, 0.0]],
        }
    }

    /// Runs a node that moves by `step` in every frame.
    fn run(ribbon: &mut Ribbon, frames: std::ops::Range<i32>, step: Vec3) {
        for frame in frames {
            ribbon.age(ONE);
            ribbon.add_point(&data(), frame * ONE);
            ribbon.place_head(&data(), step * frame as f32, step);
            ribbon.set_edges(0.5, 0.5);
        }
    }

    #[test]
    fn line_is_as_long_as_its_points_live() {
        let mut ribbon = Ribbon::new(&data(), 0, 20 * ONE, false);
        ribbon.place_head(&data(), Vec3::ZERO, Vec3::X);
        run(&mut ribbon, 1..10, Vec3::X);
        let places: Vec<_> = ribbon.points.iter().map(|p| p.position.x).collect();
        assert_eq!(places, [9.0, 8.0, 7.0, 6.0]);
        // The end stays where it was; only the oldest points go.
        ribbon.end();
        ribbon.age(ONE);
        let places: Vec<_> = ribbon.points.iter().map(|p| p.position.x).collect();
        assert_eq!(places, [9.0, 8.0, 7.0]);
        let mut parts = Vec::new();
        ribbon.for_each_pair(&data(), true, |pair| parts.push(pair.part));
        assert!((parts[2] - 2.0 / 3.0).abs() < 1e-6, "{parts:?}");
        parts.clear();
        ribbon.for_each_pair(&data(), false, |pair| parts.push(pair.part));
        assert_eq!(parts, [0.0, 0.5, 1.0]);
    }

    /// The width lies across the line and does not depend on the viewer.
    #[test]
    fn edges_lie_across_the_way_of_the_node() {
        let mut ribbon = Ribbon::new(&data(), 0, 20 * ONE, false);
        ribbon.place_head(&data(), Vec3::ZERO, Vec3::Z);
        run(&mut ribbon, 1..6, Vec3::Z);
        ribbon.for_each_pair(&data(), false, |pair| {
            let [left, right] = pair.edges;
            let across = right - left;
            assert!((across.length() - 1.0).abs() < 1e-4, "{across:?}");
            assert!(across.dot(Vec3::Z).abs() < 1e-4, "{across:?}");
        });
    }

    /// The two edges look away from each other and from the same face of the line.
    #[test]
    fn normals_lean_outwards() {
        let mut ribbon = Ribbon::new(&data(), 0, 20 * ONE, false);
        ribbon.place_head(&data(), Vec3::ZERO, Vec3::Z);
        run(&mut ribbon, 1..6, Vec3::Z);
        let mut data = data();
        data.weights.push([0.5, 0.5, 0.0, 0.0]);
        let mut pairs = 0;
        ribbon.for_each_pair(&data, false, |pair| {
            let across = pair.edges[1] - pair.edges[0];
            let face = pair.tangent.cross(across);
            let [left, right] = pair.normals;
            assert!((left.dot(across) + 0.5f32.sqrt()).abs() < 1e-4, "{pair:?}");
            assert!((right.dot(across) - 0.5f32.sqrt()).abs() < 1e-4, "{pair:?}");
            assert!(left.dot(face) > 0.0 && right.dot(face) > 0.0, "{pair:?}");
            assert!(left.dot(pair.tangent).abs() < 1e-4, "{pair:?}");
            // The tangent goes back along the way of the node.
            assert!((pair.tangent + Vec3::Z).length() < 1e-4, "{pair:?}");
            pairs += 1;
        });
        assert_eq!(pairs, 7);
    }

    #[test]
    fn opposite_directions_do_not_turn() {
        assert_eq!(shortest_arc(Vec3::X, Vec3::NEG_X), Quat::IDENTITY);
        let turned = shortest_arc(Vec3::Y, Vec3::X) * Vec3::Y;
        assert!((turned - Vec3::X).length() < 1e-6);
    }
}
