use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};

use crate::lighting::SceneLighting;
use crate::reflection::ReflectionMap;
use crate::scene_depth::SceneDepth;
use crate::shadow::{ShadowFrame, ShadowMap};
use crate::water_noise::WaterNoise;

/// What every pipeline that draws into the scene is built against.
pub struct SceneTargets<'a> {
    pub camera_bgl: &'a wgpu::BindGroupLayout,
    pub color_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub shadow: &'a ShadowMap,
    pub reflection: &'a ReflectionMap,
    pub depth: &'a SceneDepth,
    /// Only with the game's enhanced water.
    pub water_noise: Option<&'a WaterNoise>,
}

/// The camera and scene state one frame is drawn with.
pub struct SceneView<'a> {
    pub view: Mat4,
    pub projection: Mat4,
    /// Camera position in world space.
    pub eye: Vec3,
    pub shadow: ShadowFrame,
    pub lighting: &'a SceneLighting,
    /// Seconds of stage time.
    pub time: f32,
    pub screen: (u32, u32),
    /// Shader constants to replace by name, for experiments; empty in the game.
    pub overrides: &'a [(String, Vec<f32>)],
}

/// Per-frame view and lighting constants shared by the stage and character shaders
/// (bind group 0). Field order must match `CameraUniform` in the WGSL shaders.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    /// Unit vector from fighters towards their key light, in world space.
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
    /// `g_vFogMultiColor`; `w` is 1 when fog is on.
    pub fog_multiply: [f32; 4],
    /// `g_vFogAddColor`.
    pub fog_add: [f32; 4],
    /// `g_vFog`: near, far, and the scale and offset of the fog factor.
    pub fog_range: [f32; 4],
    /// `g_vHeightFog` (see [`crate::lighting::HeightFog::parameter`]).
    pub height_fog: [f32; 4],
}

impl CameraUniform {
    pub fn new(scene: &SceneView) -> Self {
        let lighting = scene.lighting;
        let light = lighting.chara_light_world(scene.view);
        let towards_light = light.object_vector(Mat4::IDENTITY);
        let view_forward = scene.view.row(2).truncate();
        let fog = &lighting.fog;
        Self {
            view_proj: (scene.projection * scene.view).to_cols_array_2d(),
            camera_pos: scene.eye.extend(1.0).to_array(),
            light_dir: towards_light.extend(0.0).to_array(),
            params: [scene.time, 0.0, 0.0, 0.0],
            light_diffuse: SceneLighting::light_color(light.diffuse).to_array(),
            light_specular: SceneLighting::light_color(light.specular).to_array(),
            rim_light: lighting
                .rim_light_parameter(light.direction, view_forward)
                .to_array(),
            fog_multiply: fog
                .multiply
                .truncate()
                .extend(f32::from(u8::from(fog.enabled)))
                .to_array(),
            fog_add: fog.add.to_array(),
            fog_range: fog.parameter().to_array(),
            height_fog: lighting.height_fog.parameter(scene.eye.y).to_array(),
        }
    }
}

/// Whether a box in world space can show up in the image `view_proj` makes.
/// Only says no when all of it lies beyond one edge of the image, so a box
/// near a corner may be kept for nothing.
pub(crate) fn box_in_view(view_proj: Mat4, min: Vec3, max: Vec3) -> bool {
    // One bit for each edge the corner lies beyond.
    let outside = |i: u8| {
        let pick = |bit: u8, low: f32, high: f32| if i & bit == 0 { low } else { high };
        let corner = Vec4::new(
            pick(1, min.x, max.x),
            pick(2, min.y, max.y),
            pick(4, min.z, max.z),
            1.0,
        );
        let c = view_proj * corner;
        [
            c.x < -c.w,
            c.x > c.w,
            c.y < -c.w,
            c.y > c.w,
            c.z < 0.0,
            c.z > c.w,
        ]
        .into_iter()
        .fold(0u8, |bits, out| bits << 1 | u8::from(out))
    };
    (0..8).fold(0x3f, |all, i| all & outside(i)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::camera::lh;

    #[test]
    fn boxes_out_of_view_are_found() {
        let view = lh::view::look_at_mat4(Vec3::ZERO, Vec3::Z, Vec3::Y);
        let view_proj = lh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0) * view;
        let seen = |center: Vec3, half: f32| {
            box_in_view(
                view_proj,
                center - Vec3::splat(half),
                center + Vec3::splat(half),
            )
        };
        assert!(seen(Vec3::Z * 10.0, 1.0));
        // Sticks into the view from the side, and around the camera.
        assert!(seen(Vec3::new(6.0, 0.0, 10.0), 1.0));
        assert!(seen(Vec3::ZERO, 500.0));
        assert!(!seen(Vec3::new(20.0, 0.0, 10.0), 1.0));
        assert!(!seen(Vec3::new(0.0, -20.0, 10.0), 1.0));
        assert!(!seen(Vec3::Z * -10.0, 1.0));
        assert!(!seen(Vec3::Z * 200.0, 1.0));
    }
}
