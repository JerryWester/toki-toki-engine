//! Collision queries against a stage's triangles.
//!
//! The game keeps the stage in a Havok world: fighters are capsules pushed
//! out of it, and the floor under them comes from a ray test. This does the
//! same on a plain triangle list. Everything here is `+ - * /` and `sqrt` in
//! a fixed order, so it gives the same bits on every platform.
//!
//! Triangles are two-sided. A body is pushed to the side it came from, which
//! is reliable as long as it moves less than its radius between two calls
//! ([`StageMesh::move_body`] splits longer moves).

use std::ops::Range;

use glam::Vec3;
use toki_formats::collision::{layer, material};

use crate::checksum::{Checksum, StateHasher};

/// Steepest surface a fighter stands on: the character proxy's 60 degree
/// maximum slope, as the smallest upward part of the surface normal.
const WALKABLE_NORMAL_Y: f32 = 0.5;
/// Tangent of the maximum slope: how far the floor may drop per metre walked
/// while a grounded fighter still follows it.
const MAX_SLOPE_TAN: f32 = 1.732_050_8;
/// `MobCheckGroundContact`'s height above the floor that counts as standing.
pub const GROUND_CONTACT: f32 = 0.2;
/// Length of the floor and ceiling rays, measured from the feet.
const RAY_REACH: f32 = 200.0;
/// The body capsule starts this far above the feet, so small steps pass
/// under it.
const CAPSULE_LIFT: f32 = 0.25;
/// Contacts resolved per step before giving up (corners need two or three).
const MAX_CONTACTS: usize = 8;
const MAX_STEPS: f32 = 64.0;
const LEAF_SIZE: usize = 4;
const EPSILON: f32 = 1e-4;
/// How far beside a triangle a vertical ray still hits it. Neighbouring
/// pieces of a stage meet only up to rounding, so without this a ray can fall
/// through the seam (Havok rounds shapes off by the same 1 cm).
const SEAM: f32 = 0.01;

/// How low a fighter gets outside the ring. The ground there is at -1.5.
const RING_OUT_FLOOR: f32 = -1.0;

/// Whether a floor is the ground around a ring, whose top is at 0.
fn is_around_ring(y: f32, material: u32) -> bool {
    const GRASS: u32 = 1;
    material == GRASS || y < -0.1
}

/// A fighter's collision size, from the `.bcs` header.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub height: f32,
    pub radius: f32,
}

impl Default for Body {
    /// Goku's size.
    fn default() -> Self {
        Self {
            height: 2.0,
            radius: 0.65,
        }
    }
}

impl Body {
    /// End points of the capsule's axis for a body standing at `feet`.
    pub(crate) fn axis(&self, feet: Vec3) -> (Vec3, Vec3) {
        let bottom = self.radius + CAPSULE_LIFT;
        let top = (self.height - self.radius).max(bottom + 0.01);
        (feet + Vec3::Y * bottom, feet + Vec3::Y * top)
    }
}

/// Where [`StageMesh::move_body`] left a body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    pub feet: Vec3,
    /// Height of the floor below, or [`RAY_REACH`] below the feet if none.
    pub floor: f32,
    /// Whether that floor is one to hover over ([`material::is_hovered_over`]),
    /// or the ground outside a ring.
    pub no_footing: bool,
}

#[derive(Debug, Clone, Copy)]
struct Triangle {
    v: [Vec3; 3],
    normal: Vec3,
    /// The collision [`layer`] it came from.
    layer: u32,
    material: u32,
}

/// Where [`StageMesh::cast_sphere`] stopped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SphereHit {
    pub center: Vec3,
    /// From the surface towards the sphere.
    pub normal: Vec3,
    /// Whether this surface can trigger a `WallDown` wall-splat (false for
    /// invisible arena boundaries).
    pub splattable: bool,
}

/// What a surface of the stage is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    /// The collision [`layer`].
    pub layer: u32,
    /// What it is made of, 0 if that is not known.
    pub material: u32,
}

impl Checksum for Surface {
    fn checksum(&self, h: &mut StateHasher) {
        self.layer.checksum(h);
        self.material.checksum(h);
    }
}

/// Where [`StageMesh::cast_ray`] stopped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    pub point: Vec3,
    /// The side of the surface that faces the ray.
    pub normal: Vec3,
    /// The collision [`layer`] of the surface.
    pub layer: u32,
    /// What it is made of, 0 if that is not known.
    pub material: u32,
}

impl RayHit {
    pub fn surface(&self) -> Surface {
        Surface {
            layer: self.layer,
            material: self.material,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    const EMPTY: Self = Self {
        min: Vec3::INFINITY,
        max: Vec3::NEG_INFINITY,
    };

    fn of(points: impl IntoIterator<Item = Vec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |b, p| Self {
            min: b.min.min(p),
            max: b.max.max(p),
        })
    }

    fn overlaps(&self, o: &Self) -> bool {
        self.min.cmple(o.max).all() && self.max.cmpge(o.min).all()
    }
}

#[derive(Debug, Clone, Copy)]
struct Node {
    bounds: Bounds,
    /// Leaf: first triangle. Inner node: index of the second child (the
    /// first child is the next node).
    first: u32,
    /// Triangles in a leaf; 0 for an inner node.
    count: u32,
}

/// A stage's solid triangles in a bounding volume tree.
#[derive(Debug, Clone)]
pub struct StageMesh {
    triangles: Vec<Triangle>,
    nodes: Vec<Node>,
    ring_out: bool,
}

impl StageMesh {
    /// Builds the tree with every triangle as a [`layer::WALL`]; `None` if no
    /// triangle has an area.
    pub fn new(triangles: impl IntoIterator<Item = [Vec3; 3]>) -> Option<Self> {
        Self::new_with_layers(triangles.into_iter().map(|v| (v, layer::WALL)))
    }

    /// Builds the tree with walls that can trigger a wall-splat (`true`) and
    /// invisible ones that can not; `None` if no triangle has an area.
    pub fn new_with_splat(triangles: impl IntoIterator<Item = ([Vec3; 3], bool)>) -> Option<Self> {
        Self::new_with_layers(triangles.into_iter().map(|(v, splattable)| {
            let layer = if splattable {
                layer::WALL
            } else {
                layer::INVISIBLE_WALL
            };
            (v, layer)
        }))
    }

    /// Builds the tree from triangles and their collision [`layer`]s; `None`
    /// if no triangle has an area.
    pub fn new_with_layers(triangles: impl IntoIterator<Item = ([Vec3; 3], u32)>) -> Option<Self> {
        Self::with_materials(triangles.into_iter().map(|(v, layer)| (v, layer, 0)))
    }

    /// [`Self::new_with_layers`] with the material of each triangle, which
    /// only the sound of steps depends on.
    pub fn with_materials(
        triangles: impl IntoIterator<Item = ([Vec3; 3], u32, u32)>,
    ) -> Option<Self> {
        let mut triangles: Vec<Triangle> = triangles
            .into_iter()
            .filter_map(|(v, layer, material)| {
                let normal = (v[1] - v[0]).cross(v[2] - v[0]).try_normalize()?;
                Some(Triangle {
                    v,
                    normal,
                    layer,
                    material,
                })
            })
            .collect();
        if triangles.is_empty() {
            return None;
        }
        let mut nodes = Vec::new();
        let all = 0..triangles.len();
        build_node(&mut triangles, all, &mut nodes);
        Some(Self {
            triangles,
            nodes,
            ring_out: false,
        })
    }

    /// Makes fighters float over the ground around the ring
    /// ([`toki_formats::stage_list::has_ring_out`]).
    pub fn with_ring_out(self, ring_out: bool) -> Self {
        Self { ring_out, ..self }
    }

    pub fn has_ring_out(&self) -> bool {
        self.ring_out
    }

    /// `BattleUtil::IsOverVoid` (`0x1402793e0`): whether the floor under a
    /// body is the ground around the ring.
    pub fn is_out_of_ring(&self, feet: Vec3, body: Body) -> bool {
        let half = body.height * 0.5;
        self.ring_out
            && (self.floor_triangle(feet + Vec3::Y * half, half + RAY_REACH))
                .is_some_and(|(y, t)| is_around_ring(y, t.material))
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// Lowest and highest corner of the whole stage.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        (self.nodes[0].bounds.min, self.nodes[0].bounds.max)
    }

    /// Calls `f` for every triangle in a leaf that touches `area`.
    fn for_each_near(&self, area: &Bounds, mut f: impl FnMut(&Triangle)) {
        // The tree is balanced, so its depth stays far below this.
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let index = stack[top] as usize;
            let node = &self.nodes[index];
            if !node.bounds.overlaps(area) {
                continue;
            }
            if node.count > 0 {
                let first = node.first as usize;
                self.triangles[first..first + node.count as usize]
                    .iter()
                    .for_each(&mut f);
            } else {
                stack[top] = node.first;
                stack[top + 1] = index as u32 + 1;
                top += 2;
            }
        }
    }

    /// Highest surface on the vertical line through `p`, between `p` and
    /// `reach` below it.
    pub fn floor_below(&self, p: Vec3, reach: f32) -> Option<f32> {
        self.floor_triangle(p, reach).map(|(y, _)| y)
    }

    /// [`Self::floor_below`] with the triangle.
    fn floor_triangle(&self, p: Vec3, reach: f32) -> Option<(f32, Triangle)> {
        let area = column(p, -reach);
        let mut best: Option<(f32, Triangle)> = None;
        self.for_each_near(&area, |t| {
            if let Some(y) = t.height_at(p.x, p.z)
                && y <= p.y
                && y >= p.y - reach
                && best.is_none_or(|(b, _)| y > b)
            {
                best = Some((y, *t));
            }
        });
        best
    }

    /// Lowest surface on the vertical line through `p`, up to `reach` above.
    pub fn ceiling_above(&self, p: Vec3, reach: f32) -> Option<f32> {
        let area = column(p, reach);
        let mut best: Option<f32> = None;
        self.for_each_near(&area, |t| {
            if let Some(y) = t.height_at(p.x, p.z)
                && y >= p.y
                && y <= p.y + reach
                && best.is_none_or(|b| y < b)
            {
                best = Some(y);
            }
        });
        best
    }

    /// The game's floor test: a ray from the middle of the body to
    /// [`RAY_REACH`] below the feet. Returns the height, and whether it is
    /// a floor to hover over ([`material::is_hovered_over`]). Around a ring
    /// it is the height that fighters float at.
    pub fn floor_under(&self, feet: Vec3, body: Body) -> (f32, bool) {
        let half = body.height * 0.5;
        self.floor_triangle(feet + Vec3::Y * half, half + RAY_REACH)
            .map_or((feet.y - RAY_REACH, false), |(y, t)| {
                if self.ring_out && is_around_ring(y, t.material) {
                    // `PhysChar::vf07` keeps the body above this height.
                    (y.max(RING_OUT_FLOOR), true)
                } else {
                    (y, material::is_hovered_over(t.material))
                }
            })
    }

    /// Moves a sphere from `from` to `to` and returns where it first touches
    /// the stage. A surface it already touches counts only if it moves
    /// further into it.
    pub fn cast_sphere(&self, from: Vec3, to: Vec3, radius: f32) -> Option<SphereHit> {
        let length = from.distance(to);
        let dir = (to - from).try_normalize()?;
        let reach = Vec3::splat(radius);
        let path = Bounds::of([from, to]);
        let area = Bounds {
            min: path.min - reach,
            max: path.max + reach,
        };
        let mut nearest = length;
        let mut hit = None;
        self.for_each_near(&area, |t| {
            if let Some((way, normal)) = t.sphere_hit(from, dir, nearest, radius) {
                nearest = way;
                hit = Some(SphereHit {
                    center: from + dir * way,
                    normal,
                    splattable: layer::is_splattable(t.layer),
                });
            }
        });
        hit
    }

    /// The first surface on the way from `from` to `to`.
    pub fn cast_ray(&self, from: Vec3, to: Vec3) -> Option<RayHit> {
        let mut nearest = 1.0;
        let mut hit = None;
        self.for_each_near(&Bounds::of([from, to]), |t| {
            if let Some((share, found)) = t.ray_hit(from, to)
                && share <= nearest
            {
                nearest = share;
                hit = Some(found);
            }
        });
        hit
    }

    /// Every surface on the way whose layer `meets` the ray, nearest first.
    pub fn ray_hits(&self, from: Vec3, to: Vec3, meets: impl Fn(u32) -> bool) -> Vec<RayHit> {
        let mut hits = Vec::new();
        self.for_each_near(&Bounds::of([from, to]), |t| {
            if meets(t.layer) {
                hits.extend(t.ray_hit(from, to));
            }
        });
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.into_iter().map(|(_, hit)| hit).collect()
    }

    /// Moves a body from `from` to `to` (feet positions), sliding along
    /// whatever is in the way. A body that is not `airborne` stays on the
    /// floor and never gets pushed up or down by walls.
    pub fn move_body(&self, from: Vec3, to: Vec3, body: Body, airborne: bool) -> Moved {
        let delta = to - from;
        let steps = (delta.length() / (body.radius * 0.5))
            .ceil()
            .clamp(1.0, MAX_STEPS);
        let step = delta / steps;
        let mut feet = from;
        let mut floor = from.y;
        let mut no_footing = false;
        for _ in 0..steps as u32 {
            let start = feet;
            feet += step;
            self.push_out(&mut feet, start, body, airborne);

            (floor, no_footing) = self.floor_under(feet, body);
            let walked = Vec3::new(feet.x - start.x, 0.0, feet.z - start.z).length();
            let follows = GROUND_CONTACT + walked * MAX_SLOPE_TAN;
            if feet.y < floor || (!airborne && feet.y - floor <= follows) {
                feet.y = floor;
            }
            if airborne {
                let half = body.height * 0.5;
                let ceiling = self.ceiling_above(feet + Vec3::Y * half, half + RAY_REACH);
                if let Some(ceiling) = ceiling {
                    feet.y = feet.y.min((ceiling - body.height).max(floor));
                }
            }
        }
        Moved {
            feet,
            floor,
            no_footing,
        }
    }

    /// Pushes the capsule at `feet` out of the walls and ceilings it
    /// overlaps, deepest contact first. `start` tells which side of a
    /// surface the body came from.
    fn push_out(&self, feet: &mut Vec3, start: Vec3, body: Body, airborne: bool) {
        for _ in 0..MAX_CONTACTS {
            let (a, b) = body.axis(*feet);
            let reach = Vec3::splat(body.radius);
            let area = Bounds {
                min: a - reach,
                max: b + reach,
            };
            let mut deepest = 0.0;
            let mut push = Vec3::ZERO;
            self.for_each_near(&area, |t| {
                if let Some(p) = t.push(a, b, body.axis(start).0, body.radius, airborne) {
                    let depth = p.length_squared();
                    if depth > deepest {
                        deepest = depth;
                        push = p;
                    }
                }
            });
            if deepest <= EPSILON * EPSILON {
                return;
            }
            *feet += push;
        }
    }
}

/// The box around a vertical ray from `p`, with room for [`SEAM`].
fn column(p: Vec3, length: f32) -> Bounds {
    let side = Vec3::new(SEAM, 0.0, SEAM);
    Bounds::of([p - side, p + side + Vec3::Y * length, p + side])
}

fn build_node(triangles: &mut [Triangle], range: Range<usize>, nodes: &mut Vec<Node>) {
    let part = &mut triangles[range.clone()];
    let index = nodes.len();
    nodes.push(Node {
        bounds: Bounds::of(part.iter().flat_map(|t| t.v)),
        first: range.start as u32,
        count: part.len() as u32,
    });
    if part.len() <= LEAF_SIZE {
        return;
    }
    // Split at the median along the longest side. The sort is stable, so
    // ties keep file order.
    let centre = |t: &Triangle| t.v[0] + t.v[1] + t.v[2];
    let spread = Bounds::of(part.iter().map(centre));
    let size = spread.max - spread.min;
    let axis = if size.x >= size.y && size.x >= size.z {
        0
    } else if size.y >= size.z {
        1
    } else {
        2
    };
    part.sort_by(|a, b| centre(a)[axis].total_cmp(&centre(b)[axis]));
    let middle = range.start + part.len() / 2;
    build_node(triangles, range.start..middle, nodes);
    nodes[index].first = nodes.len() as u32;
    nodes[index].count = 0;
    build_node(triangles, middle..range.end, nodes);
}

impl Triangle {
    /// Height of the surface at `(x, z)`, if the triangle covers it.
    fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let [a, b, c] = self.v;
        if self.normal.y.abs() < EPSILON {
            return None;
        }
        // The slack below reaches far past a pointed corner; this does not.
        if x < a.x.min(b.x).min(c.x) - SEAM
            || x > a.x.max(b.x).max(c.x) + SEAM
            || z < a.z.min(b.z).min(c.z) - SEAM
            || z > a.z.max(b.z).max(c.z) + SEAM
        {
            return None;
        }
        // Signed areas of the triangles the point makes with each side, on
        // the ground plane, against the whole triangle's.
        let side = |p: Vec3, q: Vec3| (p.x - x) * (q.z - z) - (p.z - z) * (q.x - x);
        let sides = [(b, c), (c, a), (a, b)];
        let area = (b.x - a.x) * (c.z - a.z) - (b.z - a.z) * (c.x - a.x);
        for (p, q) in sides {
            let out = if area < 0.0 { side(p, q) } else { -side(p, q) };
            let length = Vec3::new(q.x - p.x, 0.0, q.z - p.z).length();
            if out > SEAM * length {
                return None;
            }
        }
        // Height of the plane there, kept within the triangle's own.
        let y = a.y - ((x - a.x) * self.normal.x + (z - a.z) * self.normal.z) / self.normal.y;
        Some(y.clamp(a.y.min(b.y).min(c.y), a.y.max(b.y).max(c.y)))
    }

    /// How to move the capsule `a`..`b` so that it no longer overlaps, or
    /// `None` if it does not (or if this is a floor, which the floor ray
    /// handles). `came_from` is a point of the body before it moved.
    fn push(&self, a: Vec3, b: Vec3, came_from: Vec3, radius: f32, airborne: bool) -> Option<Vec3> {
        let (on_axis, on_tri) = self.closest_to_segment(a, b);
        let away = on_axis - on_tri;
        let dist = away.length();
        if dist >= radius {
            return None;
        }
        let walkable = self.normal.y.abs() >= WALKABLE_NORMAL_Y;
        if dist <= EPSILON {
            // The axis went through the surface: go back out the way it came.
            let side = self.normal.dot(came_from - self.v[0]);
            let out = if side < 0.0 {
                -self.normal
            } else {
                self.normal
            };
            if walkable && (out.y > 0.0 || !airborne) {
                return None;
            }
            return if airborne {
                Some(out * radius)
            } else {
                Some(Vec3::new(out.x, 0.0, out.z).normalize_or_zero() * radius)
            };
        }
        if walkable && away.y > 0.0 {
            return None;
        }
        if airborne {
            return Some(away * ((radius - dist) / dist));
        }
        // On foot: slide sideways until the distance is right again.
        let flat = Vec3::new(away.x, 0.0, away.z);
        let flat_dist = flat.length();
        if flat_dist <= EPSILON {
            return None;
        }
        let wanted = (radius * radius - away.y * away.y).max(0.0).sqrt();
        Some(flat * ((wanted - flat_dist) / flat_dist))
    }

    /// Where the way from `from` to `to` goes through, and after which share.
    fn ray_hit(&self, from: Vec3, to: Vec3) -> Option<(f32, RayHit)> {
        let way = to - from;
        let toward = self.normal.dot(way);
        if toward == 0.0 {
            return None;
        }
        let share = self.normal.dot(self.v[0] - from) / toward;
        let point = from + way * share;
        ((0.0..=1.0).contains(&share) && self.contains(point)).then(|| {
            let hit = RayHit {
                point,
                normal: if toward < 0.0 {
                    self.normal
                } else {
                    -self.normal
                },
                layer: self.layer,
                material: self.material,
            };
            (share, hit)
        })
    }

    /// How far a sphere at `from` can move along `dir` (at most `length`)
    /// until it touches the triangle, and the direction of the contact.
    fn sphere_hit(&self, from: Vec3, dir: Vec3, length: f32, radius: f32) -> Option<(f32, Vec3)> {
        // Close enough to count as touching.
        const TOUCH: f32 = 0.001;
        // The gap to a flat, convex shape is a convex function of the way,
        // so Newton's method closes in from before the contact and never
        // jumps past it.
        let mut way = 0.0;
        for _ in 0..32 {
            let center = from + dir * way;
            let away = center - self.closest_to_point(center);
            let gap = away.length() - radius;
            let normal = away.try_normalize().unwrap_or(-dir);
            let closing = -normal.dot(dir);
            if closing <= EPSILON {
                return None;
            }
            if gap <= TOUCH {
                return Some((way, normal));
            }
            way += gap / closing;
            if way >= length {
                return None;
            }
        }
        None
    }

    /// Closest pair of points: one on the segment, one on the triangle.
    fn closest_to_segment(&self, p: Vec3, q: Vec3) -> (Vec3, Vec3) {
        let [a, b, c] = self.v;
        let (dp, dq) = (self.normal.dot(p - a), self.normal.dot(q - a));
        if dp * dq < 0.0 {
            let hit = p + (q - p) * (dp / (dp - dq));
            if self.contains(hit) {
                return (hit, hit);
            }
        }
        let mut best = (p, self.closest_to_point(p));
        let mut best_dist = best.0.distance_squared(best.1);
        let mut offer = |pair: (Vec3, Vec3)| {
            let d = pair.0.distance_squared(pair.1);
            if d < best_dist {
                best_dist = d;
                best = pair;
            }
        };
        offer((q, self.closest_to_point(q)));
        for (s, t) in [(a, b), (b, c), (c, a)] {
            offer(closest_between_segments(p, q, s, t));
        }
        best
    }

    /// Whether a point on the triangle's plane is inside it.
    fn contains(&self, p: Vec3) -> bool {
        let [a, b, c] = self.v;
        [(a, b), (b, c), (c, a)]
            .iter()
            .all(|&(s, t)| (t - s).cross(p - s).dot(self.normal) >= 0.0)
    }

    fn closest_to_point(&self, p: Vec3) -> Vec3 {
        let flat = p - self.normal * self.normal.dot(p - self.v[0]);
        if self.contains(flat) {
            return flat;
        }
        let [a, b, c] = self.v;
        let mut best = closest_on_segment(p, a, b);
        for (s, t) in [(b, c), (c, a)] {
            let q = closest_on_segment(p, s, t);
            if q.distance_squared(p) < best.distance_squared(p) {
                best = q;
            }
        }
        best
    }
}

pub(crate) fn closest_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let ab = b - a;
    let len = ab.length_squared();
    if len <= 0.0 {
        return a;
    }
    a + ab * ((p - a).dot(ab) / len).clamp(0.0, 1.0)
}

/// Closest points of the segments `p`..`q` and `a`..`b`.
pub(crate) fn closest_between_segments(p: Vec3, q: Vec3, a: Vec3, b: Vec3) -> (Vec3, Vec3) {
    let (d1, d2, r) = (q - p, b - a, p - a);
    let (len1, len2) = (d1.length_squared(), d2.length_squared());
    let (along, c) = (d1.dot(d2), d1.dot(r));
    let denom = len1 * len2 - along * along;
    let s = if denom > EPSILON * len1 * len2 {
        ((along * d2.dot(r) - c * len2) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let on_ab = closest_on_segment(p + d1 * s, a, b);
    (closest_on_segment(on_ab, p, q), on_ab)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Two triangles spanning `a`, `a + u`, `a + u + v`, `a + v`.
    pub(crate) fn quad(a: Vec3, u: Vec3, v: Vec3) -> [[Vec3; 3]; 2] {
        [[a, a + u, a + u + v], [a, a + u + v, a + v]]
    }

    fn ground(half: f32) -> [[Vec3; 3]; 2] {
        quad(
            Vec3::new(-half, 0.0, -half),
            Vec3::Z * 2.0 * half,
            Vec3::X * 2.0 * half,
        )
    }

    #[test]
    fn sphere_stops_at_the_first_wall() {
        let mesh = StageMesh::new(
            quad(Vec3::new(5.0, 0.0, -10.0), Vec3::Z * 20.0, Vec3::Y * 10.0)
                .into_iter()
                .chain(quad(
                    Vec3::new(8.0, 0.0, -10.0),
                    Vec3::Z * 20.0,
                    Vec3::Y * 10.0,
                )),
        )
        .unwrap();
        let from = Vec3::new(0.0, 5.0, 0.0);
        let hit = mesh
            .cast_sphere(from, Vec3::new(10.0, 5.0, 0.0), 0.5)
            .unwrap();
        assert!((hit.center - Vec3::new(4.5, 5.0, 0.0)).length() < 0.01);
        assert!((hit.normal - Vec3::NEG_X).length() < 0.01);
        // A shallow angle, short of the wall, away from it, and past its end.
        let hit = mesh
            .cast_sphere(Vec3::new(4.0, 5.0, -8.0), Vec3::new(5.0, 5.0, 8.0), 0.5)
            .unwrap();
        assert!((hit.center.x - 4.5).abs() < 0.01, "{hit:?}");
        assert!(
            mesh.cast_sphere(from, Vec3::new(4.4, 5.0, 0.0), 0.5)
                .is_none()
        );
        let touching = Vec3::new(4.6, 5.0, 0.0);
        assert!(mesh.cast_sphere(touching, from, 0.5).is_none());
        assert!(
            mesh.cast_sphere(Vec3::new(0.0, 5.0, 11.0), Vec3::new(20.0, 5.0, 11.0), 0.5)
                .is_none()
        );
    }

    /// Wall along Z at `x`, from the ground to `height`.
    fn wall(x: f32, height: f32) -> [[Vec3; 3]; 2] {
        quad(Vec3::new(x, 0.0, -50.0), Vec3::Y * height, Vec3::Z * 100.0)
    }

    fn mesh(parts: &[[[Vec3; 3]; 2]]) -> StageMesh {
        StageMesh::new(parts.iter().flatten().copied()).unwrap()
    }

    const BODY: Body = Body {
        height: 2.0,
        radius: 0.65,
    };

    /// Steps `n` times by `step`.
    fn walk(m: &StageMesh, mut feet: Vec3, step: Vec3, n: usize, airborne: bool) -> Moved {
        let mut floor = 0.0;
        for _ in 0..n {
            let moved = m.move_body(feet, feet + step, BODY, airborne);
            (feet, floor) = (moved.feet, moved.floor);
        }
        Moved {
            feet,
            floor,
            no_footing: false,
        }
    }

    #[test]
    fn walls_stop_and_slide() {
        let m = mesh(&[ground(60.0), wall(5.0, 10.0)]);
        for airborne in [false, true] {
            let end = walk(&m, Vec3::ZERO, Vec3::new(0.3, 0.0, 0.1), 60, airborne).feet;
            assert!((end.x - 4.35).abs() < 0.01, "{end}");
            assert!((end.z - 6.0).abs() < 0.01, "slides along: {end}");
            // From behind the same wall stops it on that side.
            let end = walk(&m, Vec3::X * 10.0, Vec3::NEG_X * 0.3, 60, airborne).feet;
            assert!((end.x - 5.65).abs() < 0.01, "{end}");
        }
    }

    #[test]
    fn fast_moves_do_not_pass_through() {
        let m = mesh(&[ground(60.0), wall(5.0, 10.0)]);
        let to = Vec3::new(20.0, 3.0, 0.0);
        let end = m.move_body(Vec3::Y * 3.0, to, BODY, true).feet;
        assert!((end.x - 4.35).abs() < 0.01, "{end}");
    }

    #[test]
    fn corners_hold() {
        let side = quad(Vec3::new(-50.0, 0.0, 5.0), Vec3::Y * 10.0, Vec3::X * 100.0);
        let m = mesh(&[ground(60.0), wall(5.0, 10.0), side]);
        let end = walk(&m, Vec3::ZERO, Vec3::new(0.4, 0.0, 0.35), 100, false).feet;
        assert!(end.x < 4.36 && end.z < 4.36, "{end}");
        assert!(end.x > 4.3 && end.z > 4.3, "{end}");
    }

    #[test]
    fn floor_is_the_surface_below_not_the_roof() {
        let roof = ground(10.0).map(|t| t.map(|v| v + Vec3::Y * 5.0));
        let m = mesh(&[ground(60.0), roof]);
        assert_eq!(m.floor_under(Vec3::ZERO, BODY), (0.0, false));
        assert_eq!(m.floor_under(Vec3::Y * 6.0, BODY), (5.0, false));
        // Flying up inside stops with the head at the roof.
        let end = walk(&m, Vec3::Y, Vec3::Y * 0.3, 30, true).feet;
        assert!((end.y - 3.0).abs() < 0.01, "{end}");
        // Nothing below: the ray's end.
        assert_eq!(m.floor_under(Vec3::X * 100.0, BODY), (-RAY_REACH, false));
    }

    #[test]
    fn walks_slopes_up_to_the_limit() {
        for (rise, climbs) in [(0.8, true), (2.5, false)] {
            let slope = quad(
                Vec3::new(2.0, 0.0, -50.0),
                Vec3::Z * 100.0,
                Vec3::new(20.0, 20.0 * rise, 0.0),
            );
            let m = mesh(&[ground(60.0), slope]);
            let end = walk(&m, Vec3::ZERO, Vec3::X * 0.185, 40, false).feet;
            if climbs {
                assert!((end.y - (end.x - 2.0) * rise).abs() < 0.01, "{end}");
                assert!((end.x - 7.4).abs() < 0.05, "{end}");
                // And back down without leaving the ground.
                let back = walk(&m, end, Vec3::X * -0.185, 40, false);
                assert!(back.feet.x.abs() < 0.05 && back.feet.y == 0.0, "{back:?}");
            } else {
                assert!(end.x < 2.5 && end.y < 0.5, "{end}");
            }
        }
    }

    #[test]
    fn low_steps_are_climbed_and_ledges_are_not_snapped_down() {
        let step = |h: f32| {
            let top = quad(Vec3::new(3.0, h, -50.0), Vec3::Z * 100.0, Vec3::X * 20.0);
            mesh(&[ground(60.0), wall(3.0, h), top])
        };
        assert_eq!(
            walk(&step(0.2), Vec3::ZERO, Vec3::X * 0.2, 30, false)
                .feet
                .y,
            0.2
        );
        let blocked = walk(&step(0.6), Vec3::ZERO, Vec3::X * 0.2, 30, false).feet;
        assert!(blocked.y == 0.0 && blocked.x < 3.0, "{blocked}");
        let off = walk(
            &step(4.0),
            Vec3::new(5.0, 4.0, 0.0),
            Vec3::X * -0.2,
            30,
            false,
        );
        assert_eq!((off.feet.y, off.floor), (4.0, 0.0), "left in the air");
    }

    #[test]
    fn tree_finds_the_same_floors_as_a_full_scan() {
        let mut rng = crate::EmRandom::new(7);
        let mut unit = || rng.next_f32();
        let tris: Vec<[Vec3; 3]> = (0..500)
            .map(|_| {
                let p = Vec3::new(unit() * 40.0, unit() * 20.0, unit() * 40.0);
                [(); 3].map(|_| p + Vec3::new(unit() * 8.0, unit() * 3.0, unit() * 8.0))
            })
            .collect();
        let m = StageMesh::new(tris).unwrap();
        assert!(m.nodes.iter().all(|n| n.count as usize <= LEAF_SIZE));
        for _ in 0..500 {
            let p = Vec3::new(unit() * 45.0, unit() * 25.0, unit() * 45.0);
            let scan = m
                .triangles
                .iter()
                .filter_map(|t| t.height_at(p.x, p.z))
                .filter(|&y| y <= p.y)
                .fold(None, |b: Option<f32>, y| Some(b.map_or(y, |b| b.max(y))));
            assert_eq!(m.floor_below(p, 100.0), scan);
        }
    }

    #[test]
    fn rays_do_not_fall_through_seams() {
        let left = quad(Vec3::new(-9.0, 1.0, -9.0), Vec3::Z * 18.0, Vec3::X * 8.999);
        let right = quad(Vec3::new(0.001, 1.0, -9.0), Vec3::Z * 18.0, Vec3::X * 9.0);
        let m = mesh(&[left, right]);
        assert_eq!(m.floor_below(Vec3::Y * 3.0, 10.0), Some(1.0));
        assert_eq!(m.floor_below(Vec3::new(9.1, 3.0, 0.0), 10.0), None);
    }

    #[test]
    fn empty_or_flat_triangles_make_no_mesh() {
        assert!(StageMesh::new([]).is_none());
        assert!(StageMesh::new([[Vec3::ZERO, Vec3::X, Vec3::X * 2.0]]).is_none());
    }
}
