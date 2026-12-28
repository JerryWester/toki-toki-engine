//! The chosen character at the right of the character select
//! (`XG::Game::Menu::Character` and `Menu::Camera`).
//!
//! The game draws it like a fighter, with a light of its own, between the
//! background and the menu. Here it goes through the same steps as a battle.
//! Its picture then lies over the background wherever it filled the depth
//! buffer.

use std::f32::consts::{PI, TAU};

use glam::{Mat4, Quat, Vec3};
use toki_formats::chara::CharaAsset;
use toki_formats::menu_camera::MenuCamera;
use toki_formats::stage::StageLighting;

use crate::camera::{CameraUniform, SceneView};
use crate::chara::{CharaGpu, CharaPipeline};
use crate::game_shader::GameShaderCache;
use crate::lighting::SceneLighting;
use crate::post::{self, PostPass};
use crate::shadow::{ShadowFrame, ShadowMap};

/// What the camera looks at and turns around.
const TARGET: Vec3 = Vec3::Y;
const FOV_Y: f32 = std::f32::consts::FRAC_PI_4;
const NEAR: f32 = 0.1;
const FAR: f32 = 5000.0;
/// The clip of the character's own `.ean` that it stands with.
const IDLE_CLIP: usize = 0;
const FRAMES_PER_SECOND: f32 = 60.0;

/// The eye and the matrices of the menu's camera.
fn view_of(camera: &MenuCamera, aspect: f32) -> (Vec3, Mat4, Mat4) {
    let turn = Quat::from_rotation_y(camera.yaw) * Quat::from_rotation_x(camera.pitch);
    let eye = TARGET + turn * Vec3::new(0.0, 0.0, -camera.distance);
    let view = glam::camera::lh::view::look_at_mat4(eye, TARGET, turn * Vec3::Y);
    let projection = glam::camera::lh::proj::directx::perspective(FOV_Y, aspect, NEAR, FAR);
    // `Scene::SetProjectionOffset`: moves the finished picture.
    let [right, down] = camera.offset;
    let shift = Vec3::new(right / 640.0, -down / 360.0, 0.0);
    (eye, view, Mat4::from_translation(shift) * projection)
}

/// Half of the width in which the character can be taken hold of, in heights of
/// the screen.
const REACH: f32 = 0.3;

struct Shown {
    chara: CharaGpu,
    camera: MenuCamera,
    /// When it was first drawn, on the clock of the menu.
    since: Option<f32>,
}

/// What of the renderer a preview is drawn with.
pub(crate) struct Tools<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub charas: &'a CharaPipeline,
    pub shadow: &'a ShadowMap,
    pub post: &'a mut PostPass,
    pub depth: &'a wgpu::TextureView,
    pub depth_only: &'a wgpu::TextureView,
    pub camera_buffer: &'a wgpu::Buffer,
    pub camera_bind_group: &'a wgpu::BindGroup,
}

pub(crate) struct Preview {
    lighting: SceneLighting,
    files: StageLighting,
    shown: Option<Shown>,
    pipeline: wgpu::RenderPipeline,
    /// What [`PostPass`] draws to, with its size, once it is needed.
    picture: Option<((u32, u32), wgpu::Texture)>,
    picture_format: wgpu::TextureFormat,
}

impl Preview {
    /// `picture_format` is the one [`PostPass`] draws to, `format` that of the
    /// view that the select screen is drawn on.
    pub fn new(
        device: &wgpu::Device,
        picture_format: wgpu::TextureFormat,
        format: wgpu::TextureFormat,
        files: StageLighting,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("preview"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/preview.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("preview"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let scene = files.scene.as_ref();
        Self {
            lighting: scene.map_or_else(SceneLighting::fallback, SceneLighting::from_spm),
            files,
            shown: None,
            pipeline,
            picture: None,
            picture_format,
        }
    }

    pub fn show(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        charas: &CharaPipeline,
        shaders: Option<&mut GameShaderCache>,
        asset: &CharaAsset,
        camera: MenuCamera,
    ) {
        let mut chara = CharaGpu::new(
            device,
            queue,
            charas,
            asset,
            shaders,
            self.files.environment_toon.as_ref(),
            self.files.dyn_toon_light.as_ref(),
        );
        chara.play_clip(IDLE_CLIP, true, false, 0.0);
        self.shown = Some(Shown {
            chara,
            camera,
            since: None,
        });
    }

    pub fn hide(&mut self) {
        self.shown = None;
    }

    /// Turns the character by this angle, by moving the camera around it.
    pub fn turn(&mut self, by: f32) {
        if let Some(shown) = &mut self.shown {
            let yaw = shown.camera.yaw + by;
            shown.camera.yaw = (yaw + PI).rem_euclid(TAU) - PI;
        }
    }

    /// Whether this pixel of a screen of `size` pixels is near the character.
    pub fn is_near(&self, [x, _]: [f32; 2], (width, height): (u32, u32)) -> bool {
        let (width, height) = (width as f32, height as f32);
        self.shown.as_ref().is_some_and(|shown| {
            let middle = width / 2.0 * (1.0 + shown.camera.offset[0] / 640.0);
            (x - middle).abs() < REACH * height
        })
    }

    /// Draws the character on `target`, which has `size` pixels. `seconds` is
    /// a running clock.
    pub fn draw(
        &mut self,
        tools: Tools,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        seconds: f32,
    ) {
        let Some(Shown {
            chara,
            camera,
            since,
        }) = &mut self.shown
        else {
            return;
        };
        let Tools { device, queue, .. } = tools;
        let time = seconds - *since.get_or_insert(seconds);
        let lighting = &self.lighting;
        let colors = post::color_correction(&lighting.color_correction);
        tools.post.set_color_correction(queue, colors);
        tools.post.set_glare(queue, &lighting.glare, true);

        let aspect = size.0 as f32 / size.1.max(1) as f32;
        let (eye, view, projection) = view_of(camera, aspect.max(0.1));
        let light = lighting.stage_light.direction;
        let scene = SceneView {
            view,
            projection,
            eye,
            shadow: ShadowFrame::new(&lighting.shadow, light, view, projection, eye, TARGET),
            lighting,
            time,
            screen: size,
            overrides: &[],
        };
        let uniform = CameraUniform::new(&scene);
        queue.write_buffer(tools.camera_buffer, 0, bytemuck::bytes_of(&uniform));
        let frame = time * FRAMES_PER_SECOND;
        chara.update_pose(queue, Mat4::IDENTITY, 0.0, Quat::IDENTITY, frame);
        chara.update_game_constants(queue, &scene);

        let mut pass = (tools.shadow).begin(queue, encoder, &scene.shadow, scene.time);
        chara.draw_shadow(&mut pass, tools.charas);
        drop(pass);
        let mut pass = crate::begin_main_pass(
            encoder,
            tools.post.scene_view(),
            tools.post.glare_view(),
            tools.depth,
            Some(wgpu::Color::BLACK),
        );
        chara.draw(&mut pass, tools.charas, tools.camera_bind_group);
        drop(pass);

        if self.picture.as_ref().is_none_or(|(s, _)| *s != size) {
            self.picture = Some((size, self.new_picture(device, size)));
        }
        let Some((_, picture)) = &self.picture else {
            return;
        };
        (tools.post).draw(encoder, &picture.create_view(&Default::default()));
        // The menu is mixed without sRGB decoding.
        let raw = picture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.picture_format.remove_srgb_suffix()),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("preview"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&raw),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(tools.depth_only),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("preview"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn new_picture(&self, device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("preview"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.picture_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[self.picture_format.remove_srgb_suffix()],
            texture_binding_view_dimension: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_moves_the_middle_of_the_picture() {
        let camera = MenuCamera {
            distance: 3.3,
            yaw: -0.35,
            pitch: 0.23,
            offset: [320.0, 36.0],
        };
        let (eye, view, projection) = view_of(&camera, 16.0 / 9.0);
        assert!((eye.distance(TARGET) - 3.3).abs() < 1e-5);
        assert!(eye.y > TARGET.y, "it looks down");
        let middle = (projection * view).project_point3(TARGET);
        assert!((middle.x - 0.5).abs() < 1e-5, "{middle}");
        assert!((middle.y + 0.1).abs() < 1e-5, "{middle}");
    }
}
