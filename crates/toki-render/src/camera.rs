use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::lighting::SceneLighting;
use crate::reflection::ReflectionMap;
use crate::scene_depth::SceneDepth;
use crate::shadow::{ShadowFrame, ShadowMap};

/// What every pipeline that draws into the scene is built against.
pub struct SceneTargets<'a> {
    pub camera_bgl: &'a wgpu::BindGroupLayout,
    pub color_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub shadow: &'a ShadowMap,
    pub reflection: &'a ReflectionMap,
    pub depth: &'a SceneDepth,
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
        }
    }
}
