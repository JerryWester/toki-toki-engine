use glam::Vec3;

/// Coarse ground-height grid used to keep fighters on top of stage geometry.
///
/// Built once from stage collision-relevant meshes; queried with bilinear-free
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
