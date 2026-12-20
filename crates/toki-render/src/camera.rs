use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::lighting::SceneLighting;

/// Per-frame view and lighting constants shared by the stage and character shaders
/// (bind group 0). Field order must match `CameraUniform` in the WGSL shaders.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    /// Unit vector towards the key light (`GlobalLightVec0`).
    pub light_dir: [f32; 4],
    /// `x`: elapsed seconds (drives UV scrolling).
    pub params: [f32; 4],
    /// Key light diffuse colour, intensity applied (`LightColor` of light 0).
    pub light_diffuse: [f32; 4],
    /// Key light specular colour, intensity applied.
    pub light_specular: [f32; 4],
    /// `GlobalRimLight`: premultiplied rim colour scaled by the view-dependent strength
    /// in `xyz`, strength in `w` (see [`SceneLighting::rim_light_parameter`]).
    pub rim_light: [f32; 4],
}

impl CameraUniform {
    pub fn new(
        view_proj: Mat4,
        camera_pos: Vec3,
        view_forward: Vec3,
        time: f32,
        lighting: &SceneLighting,
    ) -> Self {
        let light = lighting.light_vector();
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: [camera_pos.x, camera_pos.y, camera_pos.z, 1.0],
            light_dir: [light.x, light.y, light.z, 0.0],
            params: [time, 0.0, 0.0, 0.0],
            light_diffuse: SceneLighting::light_color(lighting.diffuse).to_array(),
            light_specular: SceneLighting::light_color(lighting.specular).to_array(),
            rim_light: lighting.rim_light_parameter(view_forward).to_array(),
        }
    }
}
