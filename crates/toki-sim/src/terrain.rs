use glam::Vec3;

use toki_formats::collision::layer;

use crate::stage_mesh::{Body, Moved, RayHit, SphereHit, StageMesh};

/// What fighters stand on and bump into. Static stage data.
#[derive(Debug, Clone)]
pub enum Terrain {
    /// Ground heights only: the training arena, and stages whose map has no
    /// collision section.
    Heights(Heightfield),
    /// The stage's own collision triangles.
    Mesh(StageMesh),
}

impl Terrain {
    pub fn flat(height: f32) -> Self {
        Self::Heights(Heightfield::flat(height))
    }

    /// Where a body spawned at `feet` stands: never below the ground.
    pub fn spawn_height(&self, feet: Vec3, body: Body) -> f32 {
        const REACH: f32 = 200.0;
        // A marker inside the ground: come out on top, but do not mistake
        // the arena's lid for the ground.
        const BURIED: f32 = 10.0;
        let ground = match self {
            Self::Heights(h) => Some(h.height_at_point(feet)),
            Self::Mesh(m) => m
                .floor_below(feet + Vec3::Y * body.height * 0.5, REACH)
                .or_else(|| m.ceiling_above(feet, BURIED)),
        };
        ground.map_or(feet.y, |g| g.max(feet.y))
    }

    /// Moves a body from `from` to `to` (feet positions) as far as the
    /// stage allows.
    pub fn move_body(&self, from: Vec3, to: Vec3, body: Body, airborne: bool) -> Moved {
        match self {
            Self::Heights(h) => {
                let floor = h.height_at_point(to);
                let y = if airborne { to.y.max(floor) } else { floor };
                Moved {
                    feet: Vec3::new(to.x, y, to.z),
                    floor,
                    no_footing: false,
                }
            }
            Self::Mesh(m) => m.move_body(from, to, body, airborne),
        }
    }

    /// Whether the stage has a ring that fighters do not leave on foot.
    pub fn has_ring_out(&self) -> bool {
        matches!(self, Self::Mesh(m) if m.has_ring_out())
    }

    /// Whether a body at `feet` is over the ground around the ring.
    pub fn is_out_of_ring(&self, feet: Vec3, body: Body) -> bool {
        matches!(self, Self::Mesh(m) if m.is_out_of_ring(feet, body))
    }

    /// Where a sphere moving from `from` to `to` first touches the stage.
    pub fn cast_sphere(&self, from: Vec3, to: Vec3, radius: f32) -> Option<SphereHit> {
        match self {
            Self::Heights(h) => {
                // Treated as level ground at the height below the end.
                let floor = h.height_at_point(to) + radius;
                (from.y > floor && to.y < floor).then(|| SphereHit {
                    center: from.lerp(to, (from.y - floor) / (from.y - to.y)),
                    normal: Vec3::Y,
                    splattable: false,
                })
            }
            Self::Mesh(m) => m.cast_sphere(from, to, radius),
        }
    }

    /// Where a body moving from `from` to `to` (body centres) first touches
    /// the stage, as a share of the way (`MobBodyCastRay`, `0x140143d10`).
    /// The game sweeps the body's own shape; a sphere stands in for it.
    pub fn cast_body(&self, from: Vec3, to: Vec3, body: Body) -> Option<f32> {
        let hit = self.cast_sphere(from, to, body.radius)?;
        let length = from.distance(to);
        (length > 0.0).then(|| (from.distance(hit.center) / length).min(1.0))
    }

    /// Whether the stage is between two points (`MobSweepPoint`, `0x1401441a0`).
    pub fn blocks_ray(&self, from: Vec3, to: Vec3) -> bool {
        match self {
            Self::Heights(_) => self.cast_sphere(from, to, 0.0).is_some(),
            Self::Mesh(m) => m.cast_ray(from, to).is_some(),
        }
    }

    /// Whether a surface whose layer `meets` the ray is between two places on
    /// the ground. One that an end merely touches is not: Havok wants the ends
    /// on different sides of a triangle. The margin makes up for rounding.
    pub fn hides(&self, from: Vec3, to: Vec3, meets: impl Fn(u32) -> bool) -> bool {
        const TOUCH: f32 = 0.001;
        let is_off = |hit: &RayHit, end: Vec3| (end - hit.point).dot(hit.normal).abs() > TOUCH;
        (self.ray_hits(from, to, meets).iter()).any(|hit| is_off(hit, from) && is_off(hit, to))
    }

    /// Every surface between two points whose layer `meets` the ray, nearest
    /// first.
    pub fn ray_hits(&self, from: Vec3, to: Vec3, meets: impl Fn(u32) -> bool) -> Vec<RayHit> {
        match self {
            Self::Heights(_) => {
                let hit = meets(layer::GROUND)
                    .then(|| self.cast_sphere(from, to, 0.0))
                    .flatten();
                hit.map(|hit| RayHit {
                    point: hit.center,
                    normal: hit.normal,
                    layer: layer::GROUND,
                    material: 0,
                })
                .into_iter()
                .collect()
            }
            Self::Mesh(m) => m.ray_hits(from, to, meets),
        }
    }

    /// Lowest overhead surface above `p` within `reach`, or `fallback_ceiling`
    /// when no ceiling geometry is present (`PhysChar::m_ceilingHeightb4`).
    pub fn ceiling_above(&self, p: Vec3, reach: f32, fallback_ceiling: f32) -> f32 {
        match self {
            Self::Heights(_) => fallback_ceiling,
            Self::Mesh(m) => m
                .ceiling_above(p, reach)
                .unwrap_or(p.y + reach)
                .min(fallback_ceiling),
        }
    }
}

impl From<Heightfield> for Terrain {
    fn from(h: Heightfield) -> Self {
        Self::Heights(h)
    }
}

/// Coarse ground-height grid used to keep fighters on top of stage geometry.
///
/// Built once from the stage's visible meshes when it has no collision data; queried with bilinear-free
/// nearest-cell lookup (cheap, deterministic, and plenty for a first pass).
#[derive(Debug, Clone)]
pub struct Heightfield {
    pub min_x: f32,
    pub min_z: f32,
    pub cell: f32,
    pub cols: usize,
    pub rows: usize,
    pub heights: Vec<f32>,
    /// Height used outside the grid or where no surface was found.
    pub fallback: f32,
}

impl Heightfield {
    pub fn flat(height: f32) -> Self {
        Self {
            min_x: 0.0,
            min_z: 0.0,
            cell: 1.0,
            cols: 0,
            rows: 0,
            heights: Vec::new(),
            fallback: height,
        }
    }

    pub fn height_at(&self, x: f32, z: f32) -> f32 {
        let c = ((x - self.min_x) / self.cell).floor();
        let r = ((z - self.min_z) / self.cell).floor();
        if c < 0.0 || r < 0.0 {
            return self.fallback;
        }
        let (c, r) = (c as usize, r as usize);
        if c >= self.cols || r >= self.rows {
            return self.fallback;
        }
        self.heights[r * self.cols + c]
    }

    pub fn height_at_point(&self, p: Vec3) -> f32 {
        self.height_at(p.x, p.z)
    }
}

impl Default for Heightfield {
    fn default() -> Self {
        Self::flat(0.0)
    }
}
