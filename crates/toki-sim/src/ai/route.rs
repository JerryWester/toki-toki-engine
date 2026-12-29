//! The way around scenery (`XG::NaviPath`, and the AI's use of it at
//! 0x14007b5c0).
//!
//! A search over the triangles of the stage's [`NavMesh`] gives a list of
//! points. The fighter does not walk from one to the next: it heads for the
//! farthest one that it can see. Where nothing is in the way, or the stage has
//! no mesh, it goes straight to the goal.

use glam::Vec3;
use toki_formats::collision::layer;
use toki_formats::nav::NavMesh;

use super::Body;
use crate::checksum::{Checksum, StateHasher};

/// How near the goal or a point has to be to count as reached (the third
/// argument of 0x14007b5c0).
const REACH: f32 = 1.0;
/// Points after the first ten are not looked at once those are hidden.
const LOOKS: usize = 10;
/// The mesh may be this far above the feet, or below (0x140273b10).
const UP: f32 = 1.0;
const DOWN: f32 = -100.0;
/// How far beside the mesh a place may be (`NaviPath::m_height`).
const BESIDE: f32 = 1.0;
/// Ticks between two searches if the first one has failed.
const INTERVAL: u8 = 30;

/// `NaviPath`: the two ends, where they are on the mesh, and the points
/// between them.
#[derive(Debug, Clone, PartialEq)]
struct Path {
    start: Vec3,
    goal: Vec3,
    /// Where the ends were on the mesh, also after they have moved.
    start_on_mesh: Vec3,
    goal_on_mesh: Vec3,
    start_polygon: Option<u16>,
    goal_polygon: Option<u16>,
    has_new_start: bool,
    has_new_goal: bool,
    needs_search: bool,
    /// Once a way was found, the end of the next one has to be right above the
    /// mesh.
    is_narrow: bool,
    /// The place of the goal on the mesh is a point of its own. Stays until a
    /// way is found.
    is_goal_off: bool,
    wait: u8,
    points: Vec<Vec3>,
}

impl Default for Path {
    fn default() -> Self {
        Self {
            start: Vec3::ZERO,
            goal: Vec3::ZERO,
            start_on_mesh: Vec3::ZERO,
            goal_on_mesh: Vec3::ZERO,
            start_polygon: None,
            goal_polygon: None,
            has_new_start: false,
            has_new_goal: false,
            needs_search: true,
            is_narrow: false,
            is_goal_off: false,
            wait: 0,
            points: Vec::new(),
        }
    }
}

/// `NaviPath::Node`: how the search got to a triangle.
#[derive(Debug, Clone, Copy)]
struct Node {
    cost: f32,
    /// With the way still to go.
    total: f32,
    /// In the list of open ones, by the total.
    next: Option<u16>,
    parent: Option<u16>,
    parent_edge: i16,
    /// The side it was entered by.
    edge: i16,
    is_done: bool,
}

impl Default for Node {
    fn default() -> Self {
        const FAR: f32 = 10_000_000.0;
        Self {
            cost: FAR,
            total: FAR,
            next: None,
            parent: None,
            parent_edge: 0,
            edge: 0,
            is_done: false,
        }
    }
}

/// The nodes of all triangles, and the first open one.
struct Open {
    nodes: Vec<Node>,
    first: Option<u16>,
}

impl Open {
    fn at(&mut self, index: u16) -> &mut Node {
        &mut self.nodes[usize::from(index)]
    }

    fn set_next(&mut self, previous: Option<u16>, next: Option<u16>) {
        match previous {
            Some(previous) => self.at(previous).next = next,
            None => self.first = next,
        }
    }

    /// `NaviPath::OpenNode`: puts it into the list, unless it was reached for
    /// less.
    fn open(&mut self, index: u16, found: Node) {
        let known = *self.at(index);
        if known.is_done && found.cost >= known.cost {
            return;
        }
        let mut previous = None;
        let mut current = self.first;
        while let Some(at) = current {
            let next = self.at(at).next;
            if at == index {
                if found.cost >= known.cost {
                    return;
                }
                self.set_next(previous, next);
            } else if found.total < self.at(at).total {
                // An entry of its own that comes later goes.
                let mut other = Some(at);
                while let Some(before) = other {
                    let next = self.at(before).next;
                    if next == Some(index) {
                        self.at(before).next = known.next;
                        break;
                    }
                    other = next;
                }
                break;
            } else {
                previous = Some(at);
            }
            current = next;
        }
        self.set_next(previous, Some(index));
        *self.at(index) = Node {
            next: current,
            ..found
        };
    }
}

impl Path {
    fn set_start(&mut self, start: Vec3) {
        self.has_new_start |= start != self.start;
        self.start = start;
    }

    fn set_goal(&mut self, goal: Vec3) {
        self.has_new_goal |= goal != self.goal;
        self.goal = goal;
    }

    /// 0x140273b10, and what 0x14007b5c0 does with the outcome. `backward`
    /// searches from the goal. False if there is no way at all; one to the
    /// triangle nearest to the end counts.
    fn find(&mut self, mesh: &NavMesh, from: Vec3, to: Vec3, backward: bool) -> bool {
        self.set_start(from);
        self.set_goal(to);
        if backward {
            self.set_start(to);
            self.set_goal(from);
        }
        let is_found = self.search(mesh);
        if backward {
            self.set_start(from);
            self.set_goal(to);
        }
        if is_found {
            // `NaviPath::Invalidate`: the next one starts afresh.
            self.is_narrow = true;
            self.has_new_start = true;
            self.has_new_goal = true;
            self.needs_search = true;
            self.wait = 0;
        }
        is_found
    }

    /// `NaviPath::Search` and `NaviPath::MakePoints`.
    fn search(&mut self, mesh: &NavMesh) -> bool {
        if self.wait > 0 {
            self.wait -= 1;
            return false;
        }
        // The first costs go by the ends of the last search.
        let (old_start, old_goal) = (self.start_on_mesh, self.goal_on_mesh);
        let place = |at: Vec3, beside: f32| {
            let from = Vec3::new(at.x, at.y + UP, at.z);
            let to = Vec3::new(at.x, at.y + DOWN, at.z);
            let place = mesh.find(from, UP - DOWN, beside, UP)?;
            let straight = from + (to - from) * place.share;
            let is_off = (straight - place.point).length_squared() > 0.0;
            let point = if is_off { place.point } else { straight };
            Some((place.polygon, point, is_off))
        };
        if self.has_new_start {
            let found = place(self.start, BESIDE);
            let polygon = found.map(|(polygon, ..)| polygon);
            self.needs_search |= polygon != self.start_polygon;
            self.start_polygon = polygon;
            if let Some((_, point, _)) = found {
                self.start_on_mesh = point;
            }
        }
        if self.has_new_goal {
            let found = place(self.goal, if self.is_narrow { 0.0 } else { BESIDE });
            let polygon = found.map(|(polygon, ..)| polygon);
            self.needs_search |= polygon != self.goal_polygon || self.points.len() <= 2;
            self.goal_polygon = polygon;
            if let Some((_, point, is_off)) = found {
                self.goal_on_mesh = point;
                self.is_goal_off |= is_off;
            }
        }
        self.has_new_start = false;
        self.has_new_goal = false;
        let needs_search = std::mem::take(&mut self.needs_search);
        let (Some(start), Some(goal)) = (self.start_polygon, self.goal_polygon) else {
            self.wait = INTERVAL;
            return false;
        };
        if !needs_search {
            return false;
        }
        self.wait = INTERVAL;
        if start == goal {
            self.points.clear();
        } else {
            let (nodes, nearest) = self.reach(mesh, start, goal, old_start, old_goal);
            let is_reached = nodes[usize::from(goal)].parent.is_some();
            let end = if is_reached { goal } else { nearest };
            let mut steps = Vec::new();
            let mut next = Some(end);
            while let Some(index) = next {
                steps.push(index);
                next = nodes[usize::from(index)].parent;
            }
            if steps.len() < 2 {
                return false;
            }
            self.points.clear();
            for &index in steps.iter().rev() {
                let polygon = &mesh.polygons()[usize::from(index)];
                let side = usize::try_from(nodes[usize::from(index)].edge);
                self.add_point(match side {
                    Ok(side @ 0..3) => polygon.middle_of(side),
                    _ => polygon.center(),
                });
            }
        }
        if std::mem::take(&mut self.is_goal_off) {
            self.add_point(self.goal_on_mesh);
        }
        true
    }

    fn add_point(&mut self, point: Vec3) {
        if self.points.last() != Some(&point) {
            self.points.push(point);
        }
    }

    /// The search itself: the nodes by triangle, and the triangle nearest to
    /// the goal.
    fn reach(
        &self,
        mesh: &NavMesh,
        start: u16,
        goal: u16,
        old_start: Vec3,
        old_goal: Vec3,
    ) -> (Vec<Node>, u16) {
        let polygons = mesh.polygons();
        let mut open = Open {
            nodes: vec![Node::default(); polygons.len()],
            first: None,
        };
        *open.at(start) = Node {
            cost: 0.0,
            total: 0.0,
            parent_edge: -1,
            edge: -1,
            is_done: true,
            ..Node::default()
        };
        let first = &polygons[usize::from(start)];
        for (side, edge) in first.edges.iter().enumerate() {
            let Some(neighbor) = edge.neighbor.filter(|_| !edge.is_closed) else {
                continue;
            };
            if polygons[usize::from(neighbor)].is_closed {
                continue;
            }
            let (a, b) = (first.corners[side], first.corners[(side + 1) % 3]);
            let middle = a + (b - a) * 0.5;
            let cost = (old_start - middle).length();
            let node = Node {
                cost,
                total: (old_goal - middle).length() + cost,
                parent: Some(start),
                parent_edge: side as i16,
                edge: edge.neighbor_edge,
                ..Node::default()
            };
            open.open(neighbor, node);
        }
        let mut nearest = start;
        let mut nearest_distance = (self.goal_on_mesh - self.start_on_mesh).length_squared();
        while let Some(index) = open.first {
            let node = *open.at(index);
            open.first = node.next;
            open.at(index).is_done = true;
            let polygon = &polygons[usize::from(index)];
            for (side, edge) in polygon.edges.iter().enumerate() {
                if side as i16 == node.edge || edge.is_closed {
                    continue;
                }
                let Some(neighbor) = edge.neighbor else {
                    continue;
                };
                if polygons[usize::from(neighbor)].is_closed {
                    open.at(neighbor).is_done = true;
                    continue;
                }
                let way = match (usize::try_from(node.edge), node.parent) {
                    // Sides 0 and 1, 1 and 2, or 2 and 0.
                    (Ok(from @ 0..3), _) => {
                        let third = 3 - side - from;
                        polygon.edge_distances[(third + 1) % 3]
                    }
                    (Err(_), Some(parent)) => {
                        let parent = &polygons[usize::from(parent)];
                        let from = parent.middle_of(node.parent_edge.max(0) as usize);
                        (from - polygon.middle_of(side)).length()
                    }
                    _ => 0.0,
                };
                let cost = polygon.cost + node.cost + edge.cost + way;
                let center = polygons[usize::from(neighbor)].center();
                let distance = (self.goal_on_mesh - center).length_squared();
                let total = distance.sqrt() + cost;
                if distance < nearest_distance {
                    nearest_distance = distance;
                    nearest = neighbor;
                }
                if total >= open.at(goal).cost {
                    open.at(neighbor).is_done = true;
                    continue;
                }
                let node = Node {
                    cost,
                    total,
                    parent: Some(index),
                    parent_edge: side as i16,
                    edge: edge.neighbor_edge,
                    ..Node::default()
                };
                open.open(neighbor, node);
            }
        }
        (open.nodes, nearest)
    }
}

/// The AI's helper for getting around (`BattleAI +0x2b0`). It stays between
/// orders.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Route {
    path: Path,
    /// It follows the points of the path to `goal`.
    is_active: bool,
    backward: bool,
    /// The point it is at, if it goes forward.
    index: usize,
    goal: Vec3,
}

impl Default for Route {
    fn default() -> Self {
        Self {
            path: Path::default(),
            is_active: false,
            backward: true,
            index: 0,
            goal: Vec3::ZERO,
        }
    }
}

impl Route {
    /// Whether it goes around something.
    pub fn is_active(&self) -> bool {
        self.is_active
    }

    /// Where to head for on the way to `goal`; `None` once it is there, if
    /// something was in the way. `backward` searches from the goal, and then
    /// heads for the first point that it can see from there.
    pub fn toward(&mut self, body: &Body, goal: Vec3, backward: bool) -> Option<Vec3> {
        let Some(mesh) = body.world.nav_mesh.clone() else {
            return Some(goal);
        };
        let feet = body.own_feet();
        let terrain = &body.world.terrain;
        if !terrain.hides(feet, goal, layer::is_solid) {
            self.is_active = false;
            return Some(goal);
        }
        let has_moved = (goal - self.goal).with_y(0.0).length_squared() >= 1.0;
        if self.backward != backward || has_moved {
            self.backward = backward;
            self.is_active = false;
        }
        let mut next = goal;
        if !self.is_active {
            self.goal = goal;
            self.index = 0;
            if terrain.hides(feet, goal, layer::hides_goal)
                && self.path.find(&mesh, feet, goal, backward)
            {
                self.is_active = true;
                next = self.follow(body, feet);
                self.index = 0;
            }
        } else {
            next = self.follow(body, feet);
        }
        ((feet - goal).length() >= REACH).then_some(next)
    }

    fn follow(&mut self, body: &Body, feet: Vec3) -> Vec3 {
        let points = &self.path.points;
        let terrain = &body.world.terrain;
        let is_visible = |point: &Vec3| !terrain.hides(feet, *point, layer::is_solid);
        if self.backward {
            let mut seen = points.iter().take(LOOKS + 1);
            return seen.find(|p| is_visible(p)).copied().unwrap_or(self.goal);
        }
        if let Some(point) = points.get(self.index)
            && (feet - *point).length() < REACH
        {
            self.index += 1;
        }
        for (i, point) in points.iter().enumerate().skip(self.index).rev() {
            if is_visible(point) {
                self.index = i;
                return *point;
            }
            if i >= LOOKS {
                break;
            }
        }
        points.get(self.index).copied().unwrap_or(self.goal)
    }
}

impl Checksum for Path {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            start,
            goal,
            start_on_mesh,
            goal_on_mesh,
            start_polygon,
            goal_polygon,
            has_new_start,
            has_new_goal,
            needs_search,
            is_narrow,
            is_goal_off,
            wait,
            points,
        } = self;
        start.checksum(h);
        goal.checksum(h);
        start_on_mesh.checksum(h);
        goal_on_mesh.checksum(h);
        start_polygon.checksum(h);
        goal_polygon.checksum(h);
        has_new_start.checksum(h);
        has_new_goal.checksum(h);
        needs_search.checksum(h);
        is_narrow.checksum(h);
        is_goal_off.checksum(h);
        wait.checksum(h);
        points.checksum(h);
    }
}

impl Checksum for Route {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            path,
            is_active,
            backward,
            index,
            goal,
        } = self;
        path.checksum(h);
        is_active.checksum(h);
        backward.checksum(h);
        index.checksum(h);
        goal.checksum(h);
    }
}
