use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub light_dir: [f32; 4],
    /// `x`: elapsed seconds (drives UV scrolling).
    pub params: [f32; 4],
}

impl CameraUniform {
    pub fn from_view_proj(view_proj: Mat4, camera_pos: Vec3, time: f32) -> Self {
        let light = Vec3::new(0.45, 0.85, 0.35).normalize();
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: [camera_pos.x, camera_pos.y, camera_pos.z, 1.0],
            light_dir: [light.x, light.y, light.z, 0.0],
            params: [time, 0.0, 0.0, 0.0],
        }
    }
}
