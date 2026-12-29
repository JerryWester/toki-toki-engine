//! `#NAV`: the ground of a stage as a mesh of triangles that know their
//! neighbors, over which the AI finds its way around scenery.
//!
//! Layout from the decomp's `XG::NaviMesh` (`NaviPath.h`). Eight stages that
//! can be selected have such a file; on the others the AI goes straight.

use glam::Vec3;

use crate::bin_util::{cstr_at, expect_magic, f32_at, f32s_at, i16_at, u16_at, u32_at};
use crate::{FormatError, Result};

/// The mesh that the AI uses (0x14007b579).
const MESH: &str = "Default";
/// Files from this version on are read (`NaviMeshFile::Load`).
const MIN_VERSION: u32 = 0x30000;

const VERTEX_SIZE: usize = 0x14;
const POLYGON_SIZE: usize = 0x54;
const NONE: u16 = u16::MAX;
const NO_TRIANGLE: FormatError = FormatError::Unsupported("#NAV names a missing triangle");

/// Where the game looks for the file of a stage (0x14026d780).
pub fn nav_path(code: &str) -> String {
    format!("data/stage/{code}.nav")
}

/// One side of a triangle: from the corner with its number to the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavEdge {
    pub is_closed: bool,
    /// What it costs to cross it, besides the distance.
    pub cost: f32,
    /// The triangle behind it, and the number of this side there.
    pub neighbor: Option<u16>,
    pub neighbor_edge: i16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NavPolygon {
    pub is_closed: bool,
    pub cost: f32,
    pub corners: [Vec3; 3],
    pub edges: [NavEdge; 3],
    /// Between the middles of sides 0 and 1, 1 and 2, and 2 and 0.
    pub edge_distances: [f32; 3],
    /// Normal and distance: `dot(normal, point) + distance` is 0 on it.
    pub plane: (Vec3, f32),
}

/// A tree of upright planes that finds the triangles around a place.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Leaf(Vec<u16>),
    Split {
        x: f32,
        z: f32,
        distance: f32,
        front: usize,
        back: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NavMesh {
    polygons: Vec<NavPolygon>,
    nodes: Vec<Node>,
}

/// A place on the mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavPlace {
    pub polygon: u16,
    pub point: Vec3,
    /// How far down it is, as a share of how far was looked.
    pub share: f32,
}

impl NavMesh {
    pub fn parse(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#NAV")?;
        let version = u32_at(data, 4)?;
        if version < MIN_VERSION {
            return Err(FormatError::Unsupported("old #NAV version"));
        }
        let table = u32_at(data, 0x14)? as usize;
        for i in 0..u32_at(data, 0x10)? as usize {
            let mesh = u32_at(data, table + i * 4)? as usize;
            let name = u32_at(data, mesh)? as usize;
            if name != 0 && cstr_at(data, mesh + name)? == MESH {
                return Self::parse_mesh(data, mesh);
            }
        }
        Err(FormatError::Unsupported("#NAV without a default mesh"))
    }

    fn parse_mesh(data: &[u8], mesh: usize) -> Result<Self> {
        let offset = |at: usize| Ok::<_, FormatError>(mesh + u32_at(data, mesh + at)? as usize);
        let count = u32_at(data, mesh + 0x04)? as usize;
        let (polygons, vertices, tree) = (offset(0x08)?, offset(0x10)?, offset(0x28)?);
        let polygon = |i: usize| {
            let at = polygons + i * POLYGON_SIZE;
            let mut corners = [Vec3::ZERO; 3];
            let mut edges = [NavEdge {
                is_closed: false,
                cost: 0.0,
                neighbor: None,
                neighbor_edge: -1,
            }; 3];
            for side in 0..3 {
                let vertex = usize::from(u16_at(data, at + 0x08 + side * 2)?);
                let point = f32s_at(data, vertices + vertex * VERTEX_SIZE + 4)?;
                corners[side] = Vec3::from_array(point);
                let edge = at + 0x10 + side * 12;
                let neighbor = u16_at(data, edge + 8)?;
                if neighbor != NONE && usize::from(neighbor) >= count {
                    return Err(NO_TRIANGLE);
                }
                edges[side] = NavEdge {
                    is_closed: u32_at(data, edge)? & 1 != 0,
                    cost: f32_at(data, edge + 4)?,
                    neighbor: Some(neighbor).filter(|&n| n != NONE),
                    neighbor_edge: i16_at(data, edge + 10)?,
                };
            }
            let [x, y, z, distance] = f32s_at(data, at + 0x40)?;
            Ok(NavPolygon {
                is_closed: u32_at(data, at)? & 1 != 0,
                cost: f32_at(data, at + 4)?,
                corners,
                edges,
                edge_distances: f32s_at(data, at + 0x34)?,
                plane: (Vec3::new(x, y, z), distance),
            })
        };
        let mut found = Self {
            polygons: (0..count).map(polygon).collect::<Result<_>>()?,
            nodes: Vec::new(),
        };
        found.add_node(data, mesh, tree, 0)?;
        Ok(found)
    }

    /// Reads the tree from a node on; returns its index.
    fn add_node(&mut self, data: &[u8], mesh: usize, at: usize, depth: usize) -> Result<usize> {
        const DEEPEST: usize = 64;
        if depth > DEEPEST {
            return Err(FormatError::Unsupported("#NAV tree too deep"));
        }
        let index = self.nodes.len();
        if u32_at(data, at)? & 1 != 0 {
            let count = i16_at(data, at + 4)?.max(0) as usize;
            let list = (0..count).map(|i| u16_at(data, at + 8 + i * 2));
            let list = list.collect::<Result<Vec<_>>>()?;
            if (list.iter()).any(|&i| usize::from(i) >= self.polygons.len()) {
                return Err(NO_TRIANGLE);
            }
            self.nodes.push(Node::Leaf(list));
            return Ok(index);
        }
        self.nodes.push(Node::Leaf(Vec::new()));
        let child = |at: usize| Ok::<_, FormatError>(mesh + u32_at(data, at)? as usize);
        let front = self.add_node(data, mesh, child(at + 0x14)?, depth + 1)?;
        let back = self.add_node(data, mesh, child(at + 0x18)?, depth + 1)?;
        self.nodes[index] = Node::Split {
            x: f32_at(data, at + 0x04)?,
            z: f32_at(data, at + 0x0c)?,
            distance: f32_at(data, at + 0x10)?,
            front,
            back,
        };
        Ok(index)
    }

    /// A mesh without a file: all triangles with their neighbors, in one leaf.
    pub fn from_triangles(triangles: &[[Vec3; 3]]) -> Self {
        let middle = |t: &[Vec3; 3], side: usize| (t[side] + t[(side + 1) % 3]) * 0.5;
        let polygons = triangles.iter().enumerate().map(|(i, t)| {
            let normal = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
            let edges = std::array::from_fn(|side| {
                let (from, to) = (t[side], t[(side + 1) % 3]);
                let behind = triangles.iter().enumerate().find_map(|(j, other)| {
                    if i == j {
                        return None;
                    }
                    let shared = |&k: &usize| other[k] == to && other[(k + 1) % 3] == from;
                    Some((j, (0..3).find(shared)?))
                });
                NavEdge {
                    is_closed: false,
                    cost: 0.0,
                    neighbor: behind.map(|(j, _)| j as u16),
                    neighbor_edge: behind.map_or(-1, |(_, side)| side as i16),
                }
            });
            NavPolygon {
                is_closed: false,
                cost: 0.0,
                corners: *t,
                edges,
                edge_distances: [(0, 1), (1, 2), (2, 0)]
                    .map(|(a, b)| middle(t, a).distance(middle(t, b))),
                plane: (normal, -normal.dot(t[0])),
            }
        });
        Self {
            polygons: polygons.collect(),
            nodes: vec![Node::Leaf((0..triangles.len() as u16).collect())],
        }
    }

    pub fn polygons(&self) -> &[NavPolygon] {
        &self.polygons
    }

    /// The first triangle below `from`, at most `length` down. If there is
    /// none, the place on the mesh's rim that is nearest to the point `lift`
    /// below `from`, if it is within `radius` (`NaviMesh::FindPolygon`).
    ///
    /// The game's radius of a path is 0 here, with which a triangle right
    /// below always wins.
    pub fn find(&self, from: Vec3, length: f32, radius: f32, lift: f32) -> Option<NavPlace> {
        let mut leaves = Vec::new();
        self.collect_leaves(from, radius, &mut leaves, 0);
        let mut hit = None;
        let mut hit_distance = length;
        let mut closest = None;
        let mut best = radius * radius;
        for &index in leaves.into_iter().flatten() {
            let polygon = &self.polygons[usize::from(index)];
            let (normal, offset) = polygon.plane;
            if polygon.is_closed || normal.y == 0.0 {
                continue;
            }
            let distance = (normal.dot(from) + offset) / normal.y;
            if distance <= 0.0 || distance >= hit_distance {
                continue;
            }
            let corners = polygon.corners.map(|corner| corner - from);
            let mut is_inside = true;
            for side in [2, 0, 1] {
                let (a, b) = (corners[side], corners[(side + 1) % 3]);
                if a.cross(b).y >= 0.0 {
                    continue;
                }
                is_inside = false;
                let edge = polygon.edges[side];
                if edge.neighbor.is_some() && edge.neighbor_edge != -1 {
                    continue;
                }
                let point = nearest_from_above(a, b);
                if point.y <= 0.0 {
                    let depth = point.y + lift;
                    let value = depth * depth + (point.z * point.z + point.x * point.x);
                    if value <= best {
                        best = value;
                        closest = Some((index, point));
                    }
                }
            }
            if is_inside {
                hit_distance = distance;
                hit = Some(index);
            }
        }
        if let Some(polygon) = hit {
            return Some(NavPlace {
                polygon,
                point: from - Vec3::Y * hit_distance,
                share: hit_distance / length,
            });
        }
        closest.map(|(polygon, point)| NavPlace {
            polygon,
            point: point + from,
            share: -point.y / length,
        })
    }

    /// The leaves around a point (`NaviMesh::CollectLeaves`).
    fn collect_leaves<'a>(
        &'a self,
        point: Vec3,
        radius: f32,
        out: &mut Vec<&'a [u16]>,
        node: usize,
    ) {
        match self.nodes.get(node) {
            Some(Node::Leaf(list)) => out.push(list),
            Some(&Node::Split {
                x,
                z,
                distance,
                front,
                back,
            }) => {
                let distance = z * point.z + x * point.x + distance;
                if distance >= -radius {
                    self.collect_leaves(point, radius, out, front);
                }
                if distance <= radius {
                    self.collect_leaves(point, radius, out, back);
                }
            }
            None => {}
        }
    }
}

impl NavPolygon {
    pub fn center(&self) -> Vec3 {
        let [a, b, c] = self.corners;
        (a + b + c) * (1.0 / 3.0)
    }

    pub fn middle_of(&self, side: usize) -> Vec3 {
        (self.corners[side] + self.corners[(side + 1) % 3]) * 0.5
    }
}

/// The point of a side that is nearest to the origin, seen from above.
fn nearest_from_above(a: Vec3, b: Vec3) -> Vec3 {
    let (start, way) = (a.with_y(0.0), (b - a).with_y(0.0));
    let rate = -(start.dot(way) / way.length_squared());
    if rate < 0.0 {
        a
    } else if rate > 1.0 {
        b
    } else {
        (b - a) * rate + a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIFT: f32 = 1.0;

    /// Two triangles, one behind each side of a plane at x = 1.
    fn file() -> Vec<u8> {
        const MESH_AT: usize = 0x20;
        let mut out = Vec::new();
        let ints = |out: &mut Vec<u8>, values: &[u32]| {
            out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        };
        let floats = |out: &mut Vec<u8>, values: &[f32]| {
            out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        };
        let shorts = |out: &mut Vec<u8>, values: &[u16]| {
            out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        };
        out.extend(b"#NAV");
        ints(&mut out, &[MIN_VERSION, 0, 0, 1, 0x18, MESH_AT as u32, 0]);
        let polygons = 0x34;
        let vertices = polygons + 2 * POLYGON_SIZE as u32;
        let tree = vertices + 4 * VERTEX_SIZE as u32;
        ints(
            &mut out,
            &[0x2c, 2, polygons, 0, vertices, 0, 0, 0, 0, 0, tree],
        );
        out.extend(b"Default\0");
        for (corners, neighbor, edge) in [([0, 1, 2], 1, 1), ([3, 2, 1], 0, 1)] {
            ints(&mut out, &[0]);
            floats(&mut out, &[2.5]);
            shorts(&mut out, &corners);
            shorts(&mut out, &[0]);
            for side in 0..3 {
                ints(&mut out, &[u32::from(side == 0)]);
                floats(&mut out, &[0.0]);
                shorts(
                    &mut out,
                    &if side == 1 {
                        [neighbor, edge]
                    } else {
                        [NONE; 2]
                    },
                );
            }
            floats(&mut out, &[1.0, 2.0, 3.0, 0.0, 1.0, 0.0, -5.0]);
            ints(&mut out, &[0]);
        }
        for [x, z] in [[0.0, 0.0], [0.0, 2.0], [2.0, 0.0], [2.0, 2.0]] {
            ints(&mut out, &[0]);
            floats(&mut out, &[x, 5.0, z]);
            ints(&mut out, &[0]);
        }
        ints(&mut out, &[0]);
        floats(&mut out, &[1.0, 0.0, 0.0, -1.0]);
        ints(&mut out, &[tree + 0x1c, tree + 0x28]);
        for list in [[1, 0], [0, 1]] {
            ints(&mut out, &[1]);
            shorts(&mut out, &[2, 0]);
            shorts(&mut out, &list);
        }
        out
    }

    #[test]
    fn reads_triangles_and_tree() {
        let mesh = NavMesh::parse(&file()).unwrap();
        let [one, two] = mesh.polygons() else {
            panic!("two triangles");
        };
        assert_eq!(one.corners[1], Vec3::new(0.0, 5.0, 2.0));
        assert_eq!((one.cost, one.plane), (2.5, (Vec3::Y, -5.0)));
        assert_eq!(one.edge_distances, [1.0, 2.0, 3.0]);
        assert_eq!(
            (one.edges[1].neighbor, one.edges[1].neighbor_edge),
            (Some(1), 1)
        );
        assert_eq!(
            (two.edges[1].neighbor, two.edges[2].neighbor),
            (Some(0), None)
        );
        assert!(one.edges[0].is_closed && !one.edges[1].is_closed);
        assert_eq!(mesh.nodes.len(), 3);
        let find = |x, z| mesh.find(Vec3::new(x, 8.0, z), 100.0, 1.0, LIFT);
        assert_eq!(find(0.5, 0.5).unwrap().polygon, 0);
        assert_eq!(find(1.5, 1.5).unwrap().polygon, 1);
        assert_eq!(find(1.5, 1.5).unwrap().point.y, 5.0);
    }

    #[test]
    fn broken_files_are_refused() {
        let good = file();
        for length in [3, 0x10, 0x30, 0x60, 0x100, good.len() - 1] {
            assert!(NavMesh::parse(&good[..length]).is_err(), "{length}");
        }
        let mut old = good.clone();
        old[4..8].copy_from_slice(&0x20000u32.to_le_bytes());
        assert!(NavMesh::parse(&old).is_err());
        let mut loops = good;
        let tree = loops.len() - 0x18 - 0x1c;
        let own = (tree - 0x20) as u32;
        loops[tree + 0x14..][..4].copy_from_slice(&own.to_le_bytes());
        assert!(NavMesh::parse(&loops).is_err());
    }

    /// Beside the mesh, the rim is found within the radius.
    #[test]
    fn finds_the_rim_from_outside() {
        let y = 5.0;
        let mesh = NavMesh::from_triangles(&[[
            Vec3::new(0.0, y, 0.0),
            Vec3::new(0.0, y, 4.0),
            Vec3::new(4.0, y, 0.0),
        ]]);
        let find = |x, radius| mesh.find(Vec3::new(x, y + LIFT, 1.0), 100.0, radius, LIFT);
        let place = find(-0.5, 1.0).unwrap();
        assert!(place.point.distance(Vec3::new(0.0, y, 1.0)) < 1e-5);
        assert_eq!(find(-1.5, 1.0), None);
        assert_eq!(find(-0.5, 0.0), None);
        assert_eq!(find(0.5, 0.0).unwrap().share, LIFT / 100.0);
    }
}
