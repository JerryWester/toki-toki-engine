//! Collision geometry of an `#FMP` stage map.
//!
//! A placed object points at a collision group, a tree of colliders, and at
//! one instance record per collider with its transform, layer and body
//! settings. The shapes themselves are Havok tagfiles ([`crate::havok`]) or
//! plain primitives.
//!
//! Everything a fighter or the camera can touch is flattened into
//! world-space triangles.
//! Only the intact state of destructible objects is read.

use glam::{Mat4, Quat, Vec3};

use crate::bin_util::*;
use crate::fmp::{is_quest_object, read_mat3x4};
use crate::havok::{ShapeMesh, read_shape};
use crate::{FormatError, Result};

/// `#FMP` version whose collider records this reads. A few event and lobby
/// maps are older (0x208xx) and use another layout.
const VERSION: u32 = 0x20900;

const GROUP_STRIDE: usize = 0x0C;
const COLLIDER_STRIDE: usize = 0x28;
const INSTANCE_STRIDE: usize = 0x50;
const PART_STRIDE: usize = 0x28;
const NONE: u32 = u32::MAX;

/// Collision layer ids (the map's own table lists 63).
pub mod layer {
    pub const GROUND: u32 = 1;
    pub const WALL: u32 = 2;
    pub const INVISIBLE_WALL: u32 = 3;
    pub const BG_OBJECT: u32 = 4;
    pub const WATER: u32 = 6;
    pub const BG_OBJECT_BIG: u32 = 9;
    pub const INVISIBLE_WALL_CAMERA: u32 = 12;
    pub const CAMERA_ONLY: u32 = 13;

    /// The layers the game's `CheckBg` ray tests hit. The rest are broken
    /// pieces, water, event triggers and camera-only walls.
    pub fn is_solid(layer: u32) -> bool {
        matches!(
            layer,
            GROUND | WALL | INVISIBLE_WALL | BG_OBJECT | BG_OBJECT_BIG | INVISIBLE_WALL_CAMERA
        )
    }

    /// The layers that stop the battle camera (`Camera`, layer 22).
    pub fn stops_camera(layer: u32) -> bool {
        matches!(
            layer,
            GROUND | WALL | BG_OBJECT | BG_OBJECT_BIG | INVISIBLE_WALL_CAMERA | CAMERA_ONLY
        )
    }

    /// The layers that have the AI look for a way around (layer 28).
    pub fn hides_goal(layer: u32) -> bool {
        matches!(layer, GROUND | WALL | BG_OBJECT | BG_OBJECT_BIG)
    }

    /// The layers where effects look for the ground (`CheckWaterSurface`, layer 27).
    pub fn stops_effects(layer: u32) -> bool {
        matches!(layer, GROUND | WALL | BG_OBJECT | WATER | 7 | BG_OBJECT_BIG)
    }

    /// Whether a downward-facing surface counts as a ceiling for a launched
    /// fighter (`BattleUtil::HitsCeiling`, `0x140279620`): walls and invisible
    /// walls only, not the underside of the ground or of an object.
    pub fn is_ceiling(layer: u32) -> bool {
        matches!(layer, WALL | INVISIBLE_WALL)
    }

    /// Whether a solid surface can trigger a `WallDown` wall-splat on knockback.
    /// Excludes invisible arena boundary walls (`INVISIBLE_WALL`, `INVISIBLE_WALL_CAMERA`).
    pub fn is_splattable(layer: u32) -> bool {
        matches!(layer, GROUND | WALL | BG_OBJECT | BG_OBJECT_BIG)
    }
}

/// What collision surfaces are made of ([`CollisionTriangle::material`]).
pub mod material {
    /// Material 16: the floors nobody sees, such as those of the sky and
    /// space stages, and a few surfaces of objects.
    const NO_FOOTING: u32 = 0x10;

    /// Whether a fighter above such a surface hovers even where it touches it
    /// (`Mob::Func0C8B00() & 0x10`). The collision layer has no say in this.
    pub fn is_hovered_over(material: u32) -> bool {
        // `PhysChar::vf07` takes "none" for 0.
        material != u32::MAX && material & NO_FOOTING != 0
    }
}

/// Objects the game only switches on in one mode: split-screen, and two
/// kinds of online raid.
const MODE_OBJECTS: [&str; 3] = ["LOCALBATTLE", "GBBBATTLE", "ORERAID"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionTriangle {
    pub vertices: [Vec3; 3],
    /// A [`layer`] that stops fighters, the camera or both.
    pub layer: u32,
    /// What the surface is made of; steps sound different on each.
    pub material: u32,
}

/// A stage's solid surfaces in world space, and those only the camera hits.
#[derive(Debug, Clone, Default)]
pub struct CollisionMesh {
    pub triangles: Vec<CollisionTriangle>,
    /// Shapes that could not be read.
    pub warnings: Vec<String>,
}

impl CollisionMesh {
    /// The triangles on the layers a filter keeps, such as [`layer::is_solid`].
    pub fn on_layers(&self, keep: fn(u32) -> bool) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.triangles
            .iter()
            .filter(move |t| keep(t.layer))
            .map(|t| t.vertices)
    }

    /// Reads the collision section of an `#FMP` file. `objects` holds the
    /// name, record offset and transform of each placed object.
    pub(crate) fn from_fmp<'a>(
        d: &[u8],
        objects: impl Iterator<Item = (&'a str, usize, Mat4)>,
    ) -> Result<Self> {
        let mut mesh = Self::default();
        if u32_at(d, 0x38)? == 0 {
            return Ok(mesh);
        }
        if u32_at(d, 4)? != VERSION {
            return Err(FormatError::Unsupported("#FMP collision version"));
        }
        for (name, record, transform) in objects {
            if MODE_OBJECTS.contains(&name) || is_quest_object(name) {
                continue;
            }
            let group = u16_at(d, record + 0x08)?;
            let instances = u32_at(d, record + 0x0C)? as usize;
            if group == u16::MAX || instances == 0 {
                continue;
            }
            let group = u32_at(d, 0x3C)? as usize + group as usize * GROUP_STRIDE;
            let mut tree = ColliderTree {
                d,
                count: u32_at(d, group + 4)?,
                colliders: u32_at(d, group + 8)? as usize,
                instances,
                visited: 0,
                object: name,
                mesh: &mut mesh,
            };
            if tree.count > 0 {
                tree.visit(0, None, transform)?;
            }
        }
        Ok(mesh)
    }
}

/// Walks one object's colliders.
struct ColliderTree<'a> {
    d: &'a [u8],
    count: u32,
    colliders: usize,
    instances: usize,
    /// Colliders seen so far, to stop at a cyclic link.
    visited: u32,
    object: &'a str,
    mesh: &'a mut CollisionMesh,
}

impl ColliderTree<'_> {
    /// Visits a collider, its children and its later siblings. `intact` is
    /// set below a collider that has an "intact" body: the game then builds
    /// one static body out of the whole subtree, and the value is that
    /// body's layer (or [`NONE`] to keep each shape's own).
    fn visit(&mut self, mut index: u32, intact: Option<u32>, parent: Mat4) -> Result<()> {
        let d = self.d;
        while index != NONE {
            self.visited += 1;
            if index >= self.count || self.visited > self.count {
                return Err(FormatError::Unsupported("#FMP collider tree"));
            }
            let collider = self.colliders + index as usize * COLLIDER_STRIDE;
            let instance = self.instances + index as usize * INSTANCE_STRIDE;
            let transform = parent * read_mat3x4(d, instance + 0x20)?;
            let intact = match (intact, u32_at(d, instance + 0x0C)? as usize) {
                (None, body) if body != 0 => Some(u32_at(d, body + 8)?),
                (outer, _) => outer,
            };
            self.add_shapes(collider, instance, intact, transform)?;
            let child = u32_at(d, collider + 0x04)?;
            if child != NONE {
                self.visit(child, intact, transform)?;
            }
            index = u32_at(d, collider + 0x08)?;
        }
        Ok(())
    }

    /// Adds a collider's solid shapes. Each shape has its own layer in the
    /// instance, and one part per surface material.
    fn add_shapes(
        &mut self,
        collider: usize,
        instance: usize,
        intact: Option<u32>,
        transform: Mat4,
    ) -> Result<()> {
        let d = self.d;
        let shapes = u32_at(d, collider + 0x10)? as usize;
        let layers = u32_at(d, instance + 0x04)? as usize;
        let layer_count = u32_at(d, instance)? as usize;
        for i in 0..u32_at(d, collider + 0x0C)? as usize {
            let layer = match intact.filter(|&l| l != NONE) {
                Some(layer) => layer,
                None if i < layer_count => u32_at(d, layers + i * 8)?,
                None => continue,
            };
            if !(layer::is_solid(layer) || layer::stops_camera(layer)) {
                continue;
            }
            let parts = u32_at(d, shapes + i * 8 + 4)? as usize;
            for part in 0..u32_at(d, shapes + i * 8)? as usize {
                self.add_part(collider, parts + part * PART_STRIDE, layer, transform)?;
            }
        }
        Ok(())
    }

    fn add_part(
        &mut self,
        collider: usize,
        part: usize,
        layer: u32,
        transform: Mat4,
    ) -> Result<()> {
        let d = self.d;
        let material = u32_at(d, part)?;
        match read_part(d, part) {
            Ok(s) => {
                let v: Vec<Vec3> = s
                    .vertices
                    .iter()
                    .map(|&v| transform.transform_point3(v))
                    .collect();
                self.mesh
                    .triangles
                    .extend(s.triangles.iter().map(|t| CollisionTriangle {
                        vertices: t.map(|i| v[i as usize]),
                        layer,
                        material,
                    }));
            }
            Err(e) => {
                let name = cstr_at(d, u32_at(d, collider)? as usize)?;
                self.mesh
                    .warnings
                    .push(format!("collision {}/{name}: {e}", self.object));
            }
        }
        Ok(())
    }
}

/// What a loose piece of the stage is as a body.
#[derive(Debug, Clone, PartialEq)]
pub struct LooseBody {
    /// The corners of its convex shape.
    pub points: Vec<Vec3>,
    /// How far the shape reaches beyond them.
    pub margin: f32,
    /// In kilograms.
    pub mass: f32,
    pub center_of_mass: Vec3,
    /// Around the axes of `inertia_rotation`, for a mass of one.
    pub unit_inertia: Vec3,
    pub inertia_rotation: Quat,
    pub friction: f32,
    pub restitution: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
}

impl LooseBody {
    /// The body of the object whose record is at `record`, if its first collider has one.
    pub(crate) fn of_object(d: &[u8], record: usize) -> Result<Option<Self>> {
        const MATERIAL_STRIDE: usize = 0x18;
        const MOTION_STRIDE: usize = 0x1C;

        let offset_at = |at: usize| u32_at(d, at).map(|v| v as usize);
        if u32_at(d, 4)? != VERSION {
            return Err(FormatError::Unsupported("#FMP collision version"));
        }
        let (group, instance) = (u16_at(d, record + 0x08)?, offset_at(record + 0x0C)?);
        if group == u16::MAX || instance == 0 {
            return Ok(None);
        }
        let group = offset_at(0x3C)? + group as usize * GROUP_STRIDE;
        let body = offset_at(instance + 0x08)?;
        if u32_at(d, group + 4)? == 0 || body == 0 {
            return Ok(None);
        }
        let collider = offset_at(group + 8)?;
        let (shapes, count) = (offset_at(collider + 0x10)?, u32_at(d, collider + 0x0C)?);
        if count == 0 || u32_at(d, shapes)? == 0 {
            return Ok(None);
        }
        let shape = read_part(d, offset_at(shapes + 4)?)?;

        let material = offset_at(0x1C)? + u16_at(d, body)? as usize * MATERIAL_STRIDE;
        let [friction, _, restitution] = f32s_at::<3>(d, material + 0x08)?;
        let [linear_damping, angular_damping] = match u16_at(d, body + 2)? {
            u16::MAX => [0.0; 2],
            motion => f32s_at(d, offset_at(0x24)? + motion as usize * MOTION_STRIDE + 0x14)?,
        };
        let [mass] = f32s_at(d, body + 0x0C)?;
        let center_of_mass = Vec3::from(f32s_at::<3>(d, body + 0x28)?);
        let unit_inertia = Vec3::from(f32s_at::<3>(d, body + 0x38)?);
        // The three numbers of a unit quaternion whose fourth is positive.
        let turn = Vec3::from(f32s_at::<3>(d, body + 0x44)?);
        let w = (1.0 - turn.length_squared()).max(0.0).sqrt();
        Ok(Some(Self {
            points: shape.vertices,
            margin: shape.margin,
            mass,
            center_of_mass,
            unit_inertia,
            inertia_rotation: Quat::from_xyzw(turn.x, turn.y, turn.z, w).normalize(),
            friction,
            restitution,
            linear_damping,
            angular_damping,
        }))
    }
}

fn read_part(d: &[u8], part: usize) -> Result<ShapeMesh> {
    let primitive = u32_at(d, part + 0x04)? as usize;
    if primitive != 0 {
        return read_primitive(d, primitive);
    }
    let size = u32_at(d, part + 0x10)? as usize;
    let offset = u32_at(d, part + 0x14)? as usize;
    read_shape(slice_at(d, offset, size)?)
}

/// Boxes and upright cylinders. No solid shape uses the other primitives or
/// a rotated one.
fn read_primitive(d: &[u8], o: usize) -> Result<ShapeMesh> {
    let centre = Vec3::from(f32s_at::<3>(d, o + 0x04)?);
    let rotation = f32s_at::<3>(d, o + 0x10)?;
    if rotation.iter().any(|r| r.abs() > 0.001) {
        return Err(FormatError::Unsupported("rotated collision primitive"));
    }
    let p = f32s_at::<7>(d, o + 0x1C)?;
    match u32_at(d, o)? {
        1 => {
            let half = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
            let ring = half.map(|[x, z]| Vec3::new(x * p[0], 0.0, z * p[2]));
            Ok(prism(&ring, centre, p[1], -p[1]))
        }
        3 if p[1] == p[4] && p[3] == p[6] => {
            const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
            let ring = [
                [1.0, 0.0],
                [DIAGONAL, DIAGONAL],
                [0.0, 1.0],
                [-DIAGONAL, DIAGONAL],
                [-1.0, 0.0],
                [-DIAGONAL, -DIAGONAL],
                [0.0, -1.0],
                [DIAGONAL, -DIAGONAL],
            ]
            .map(|[x, z]| Vec3::new(p[1] + x * p[0], 0.0, p[3] + z * p[0]));
            Ok(prism(&ring, centre, p[2].max(p[5]), p[2].min(p[5])))
        }
        _ => Err(FormatError::Unsupported("collision primitive type")),
    }
}

/// A closed prism over a convex outline, from height `bottom` to `top`.
fn prism(ring: &[Vec3], centre: Vec3, top: f32, bottom: f32) -> ShapeMesh {
    let n = ring.len() as u32;
    let at = |y: f32| ring.iter().map(move |&v| centre + v + Vec3::Y * y);
    let vertices = at(top).chain(at(bottom)).collect();
    let mut triangles = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, n + j], [i, n + j, n + i]]);
    }
    for i in 2..n {
        triangles.extend([[0, i, i - 1], [n, n + i - 1, n + i]]);
    }
    ShapeMesh {
        vertices,
        triangles,
        margin: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmp::Fmp;
    use crate::havok::tests::quad_tagfile;

    /// Appends blocks to a file and patches the offsets between them.
    struct Builder(Vec<u8>);

    impl Builder {
        fn put(&mut self, o: usize, v: u32) {
            self.0[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn put_f(&mut self, o: usize, v: f32) {
            self.put(o, v.to_bits());
        }
        fn alloc(&mut self, len: usize) -> usize {
            let o = self.0.len();
            self.0.resize(o + len, 0);
            o
        }
        /// A 3x4 matrix that only translates.
        fn translation(&mut self, o: usize, t: [f32; 3]) {
            for (i, v) in t.into_iter().enumerate() {
                self.put_f(o + i * 16, 1.0);
                self.put_f(o + 36 + i * 4, v);
            }
        }
    }

    const PIECE: u32 = 5;

    /// The box shape is two parts (a box and a quad), and is followed by a
    /// quad on the broken-piece layer.
    ///
    /// One object at x = 100 with three colliders: a root without shapes, a
    /// child at y = 10 with a quad on the broken-piece layer, and a sibling
    /// of the child with a box on the ground layer. The root's intact body
    /// has `intact_layer` if given.
    fn map(name: &str, intact_layer: Option<u32>) -> Vec<u8> {
        let mut b = Builder(vec![0; 0x100]);
        b.0[..4].copy_from_slice(b"#FMP");
        b.put(4, VERSION);
        let text = b.alloc(name.len() + 1);
        b.0[text..text + name.len()].copy_from_slice(name.as_bytes());

        let object = b.alloc(0x54);
        b.put(0x30, 1);
        b.put(0x34, object as u32);
        b.put(object, text as u32);
        b.translation(object + 0x24, [100.0, 0.0, 0.0]);

        let group = b.alloc(GROUP_STRIDE);
        let colliders = b.alloc(3 * COLLIDER_STRIDE);
        let instances = b.alloc(3 * INSTANCE_STRIDE);
        b.put(0x38, 1);
        b.put(0x3C, group as u32);
        b.put(group + 4, 3);
        b.put(group + 8, colliders as u32);
        b.put(object + 0x0C, instances as u32);
        for (i, (child, sibling, y)) in [(1, NONE, 0.0), (NONE, 2, 10.0), (NONE, NONE, 0.0)]
            .into_iter()
            .enumerate()
        {
            let c = colliders + i * COLLIDER_STRIDE;
            b.put(c, text as u32);
            b.put(c + 4, child);
            b.put(c + 8, sibling);
            b.translation(instances + i * INSTANCE_STRIDE + 0x20, [0.0, y, 0.0]);
        }
        if let Some(l) = intact_layer {
            let body = b.alloc(12);
            b.put(body + 8, l);
            b.put(instances + 0x0C, body as u32);
        }

        let quad = quad_tagfile(1.0);
        let hkx = b.alloc(quad.len());
        b.0[hkx..].copy_from_slice(&quad);
        let primitive = b.alloc(0x38);
        b.put(primitive, 1);
        for i in 0..3 {
            b.put_f(primitive + 0x1C + i * 4, (i + 1) as f32);
        }
        for (i, layer) in [(1, PIECE), (2, layer::GROUND)] {
            let parts = b.alloc(2 * PART_STRIDE);
            for part in [parts, parts + PART_STRIDE] {
                b.put(part + 0x10, quad.len() as u32);
                b.put(part + 0x14, hkx as u32);
            }
            let list = b.alloc(16);
            b.put(list, 1);
            b.put(list + 4, parts as u32);
            let mut shape_count = 1;
            if i == 2 {
                b.put(parts + 4, primitive as u32);
                b.put(list, 2);
                b.put(list + 8, 1);
                b.put(list + 12, (parts + PART_STRIDE) as u32);
                shape_count = 2;
            }
            b.put(colliders + i * COLLIDER_STRIDE + 0x0C, shape_count);
            b.put(colliders + i * COLLIDER_STRIDE + 0x10, list as u32);
            let def = b.alloc(16);
            b.put(def, layer);
            b.put(def + 8, PIECE);
            b.put(instances + i * INSTANCE_STRIDE, shape_count);
            b.put(instances + i * INSTANCE_STRIDE + 4, def as u32);
        }
        b.0
    }

    fn triangles(d: &[u8]) -> Vec<CollisionTriangle> {
        let fmp = Fmp::parse(d).unwrap();
        assert_eq!(fmp.collision.warnings, [""; 0]);
        fmp.collision.triangles.clone()
    }

    #[test]
    fn keeps_solid_layers_and_places_them() {
        let tris = triangles(&map("ROCK", None));
        assert_eq!(tris.len(), 14, "both parts of the ground shape");
        assert!(tris.iter().all(|t| t.layer == layer::GROUND));
        let points = || tris.iter().flat_map(|t| t.vertices);
        let min = points().fold(Vec3::INFINITY, Vec3::min);
        let max = points().fold(Vec3::NEG_INFINITY, Vec3::max);
        assert_eq!(min, Vec3::new(99.0, -2.0, -3.0));
        assert_eq!(max, Vec3::new(101.0, 2.0, 3.0));
        for t in &tris[..12] {
            let [a, b, c] = t.vertices;
            let outward = (b - a).cross(c - a).dot(a - Vec3::X * 100.0);
            assert!(outward > 0.0, "{t:?}");
        }
    }

    #[test]
    fn intact_body_makes_its_pieces_solid() {
        let tris = triangles(&map("HOUSE", Some(layer::BG_OBJECT)));
        assert_eq!(tris.len(), 18);
        assert!(tris.iter().all(|t| t.layer == layer::BG_OBJECT));
        assert_eq!(tris[0].vertices[0], Vec3::new(99.0, 10.0, -1.0));
        // Without a layer of its own the body keeps each shape's.
        assert_eq!(triangles(&map("HOUSE", Some(NONE))).len(), 14);
    }

    #[test]
    fn skips_split_screen_walls_and_quest_objects() {
        for name in ["LOCALBATTLE", "GBBGATE_to_BFtwh", "QUEST_DB_COLLECT"] {
            assert!(triangles(&map(name, None)).is_empty(), "{name}");
        }
    }

    #[test]
    fn bad_collision_does_not_fail_the_map() {
        let mut d = map("ROCK", None);
        d[4] = 1;
        let fmp = Fmp::parse(&d).unwrap();
        assert_eq!(fmp.objects.len(), 1);
        assert_eq!(fmp.collision.warnings.len(), 1);
    }

    #[test]
    fn reads_the_rocks_of_a_ground() {
        let mut b = Builder(map("FragmentsF00_soil00", None));
        let at = |b: &Builder, o: usize| u32_at(&b.0, o).unwrap() as usize;
        // The third collider has the box. It stands for the only one.
        let (group, object) = (at(&b, 0x3C), at(&b, 0x34));
        let collider = at(&b, group + 8) + 2 * COLLIDER_STRIDE;
        let instance = at(&b, object + 0x0C) + 2 * INSTANCE_STRIDE;
        b.put(group + 4, 1);
        b.put(group + 8, collider as u32);
        b.put(object + 0x0C, instance as u32);

        let body = b.alloc(0x50);
        b.put(instance + 0x08, body as u32);
        for (o, v) in [(0x0C, 20.0), (0x2C, 0.5), (0x38, 0.1), (0x48, 0.6)] {
            b.put_f(body + o, v);
        }
        let material = b.alloc(0x18);
        b.put(0x1C, material as u32);
        for (o, v) in [(0x08, 0.5), (0x0C, 0.6), (0x10, 0.4)] {
            b.put_f(material + o, v);
        }
        let motion = b.alloc(0x1C);
        b.put(0x24, motion as u32);
        b.put_f(motion + 0x18, 0.05);

        let text = b.alloc(16);
        b.0[text..text + 12].copy_from_slice(b"Fragments_10");
        // Two members, which are both the one object.
        let members = b.alloc(4);
        let table = b.alloc(12);
        b.put(0x28, 1);
        b.put(0x2C, table as u32);
        b.put(table, text as u32);
        b.put(table + 4, 2);
        b.put(table + 8, members as u32);

        let fmp = Fmp::parse(&b.0).unwrap();
        assert_eq!(fmp.collision.warnings, [""; 0]);
        let found: Vec<_> = (fmp.rocks.iter())
            .map(|r| (r.ground, r.number, r.object))
            .collect();
        assert_eq!(found, [(10, 0, 0), (10, 1, 0)]);
        let body = &fmp.rocks[0].body;
        let high = body.points.iter().copied().fold(Vec3::MIN, Vec3::max);
        assert_eq!(high, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!((body.mass, body.center_of_mass.y), (20.0, 0.5));
        assert_eq!((body.friction, body.restitution), (0.5, 0.4));
        assert_eq!((body.linear_damping, body.angular_damping), (0.0, 0.05));
        assert!((body.inertia_rotation.w - 0.8).abs() < 1e-5);

        // A group named otherwise has none.
        b.0[text] = b'X';
        assert!(Fmp::parse(&b.0).unwrap().rocks.is_empty());
    }
}
