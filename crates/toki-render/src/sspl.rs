//! Stage Screen-Space Point Lighting (`SceneSSPLManager.cpp`,
//! `LightingInterface.cpp`, `SSPL_BB_RANGE_SQUARE_FAST_S1..15`).
//!
//! Renders up to [`MAX_SSPL_LIGHTS`] (`15`) dynamic VFX point lights onto opaque
//! stage geometry using the captured [`SceneDepth`] buffer and the character
//! stencil mask bit (`0x80`, written by `SceneMaskStencilApplyingMCbFunctor`)
//! so characters are excluded (they receive DynToon lighting instead).

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use crate::camera::SceneView;
use crate::lighting::DynamicPointLight;
use crate::scene_depth::{self, SceneDepth};

/// `SceneSSPLManager::SSPL_SOURCE_RENDER_NUM_MAX`.
pub const MAX_SSPL_LIGHTS: usize = 15;

/// `LightingInterface::Update`: `src->color.a *= 0.4f`.
pub const SSPL_ALPHA_SCALE: f32 = 0.4;

/// Stencil mask bit written by characters (`SceneMaskStencilApplyingMCbFunctor`).
pub const CHARA_STENCIL_BIT: u32 = 0x80;

/// GPU uniform block matching `SsplUniform` in `shaders/sspl.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SsplUniform {
    pub inv_proj: [f32; 4],
    pub depth_decode: [f32; 4],
    pub counts: [u32; 4],
    pub colors: [[f32; 4]; MAX_SSPL_LIGHTS],
    pub positions: [[f32; 4]; MAX_SSPL_LIGHTS],
}

impl SsplUniform {
    /// Packs up to [`MAX_SSPL_LIGHTS`] active stage lights (`(enable_mask & 2) != 0`)
    /// matching `LightingInterface::Update` + `SceneSSPLManager::setSSPLShaderConstants`.
    pub fn build(view: Mat4, projection: Mat4, lights: &[DynamicPointLight]) -> Self {
        let mut colors = [[0.0, 0.0, 0.0, 1.0]; MAX_SSPL_LIGHTS];
        let mut positions = [[0.0, 0.0, 0.0, 1.0]; MAX_SSPL_LIGHTS];
        let mut count = 0usize;

        for light in lights {
            if count >= MAX_SSPL_LIGHTS {
                break;
            }
            if (light.enable_mask & 2) == 0 {
                continue;
            }
            // A dark light still takes one of the 15 places, as in the game.
            let alpha = light.diffuse.w * SSPL_ALPHA_SCALE;
            let span = light.attenuation_end - light.attenuation_start;
            let attn0 = if span > f32::EPSILON { 1.0 / span } else { 0.0 };
            let attn1 = light.attenuation_end;
            let vp = view.transform_point3(light.position);
            colors[count] = [
                light.diffuse.x * alpha,
                light.diffuse.y * alpha,
                light.diffuse.z * alpha,
                attn1,
            ];
            positions[count] = [vp.x, vp.y, vp.z, attn0];
            count += 1;
        }

        let inv_px = if projection.x_axis.x.abs() > f32::EPSILON {
            1.0 / projection.x_axis.x
        } else {
            0.0
        };
        let inv_py = if projection.y_axis.y.abs() > f32::EPSILON {
            1.0 / projection.y_axis.y
        } else {
            0.0
        };

        Self {
            inv_proj: [inv_px, inv_py, 0.0, 0.0],
            depth_decode: scene_depth::decode_parameter(projection).to_array(),
            counts: [count as u32, 0, 0, 0],
            colors,
            positions,
        }
    }

    pub fn light_count(&self) -> usize {
        self.counts[0] as usize
    }
}

/// Returns true if any light in `lights` targets stage SSPL with non-zero strength/range.
pub fn has_stage_lights(lights: &[DynamicPointLight]) -> bool {
    lights.iter().any(|l| {
        (l.enable_mask & 2) != 0 && l.diffuse.w * SSPL_ALPHA_SCALE > 0.0 && l.attenuation_end > 0.0
    })
}

/// Fullscreen additive SSPL pass reading [`SceneDepth`] and testing the character stencil bit.
pub struct SsplPass {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    has_stencil: bool,
}

impl SsplPass {
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        scene_depth: &SceneDepth,
    ) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sspl-uniform"),
            size: std::mem::size_of::<SsplUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sspl-depth-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sspl-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sspl-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&scene_depth.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sspl-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sspl.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sspl-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let has_stencil = depth_format.has_stencil_aspect();
        let stencil = if has_stencil {
            // `SceneSSPLManager.cpp`: `ref = 0x80`, `func = NotEqual (6)`, `read_mask = 0x80`
            // — excludes characters (which set bit `0x80`) while lighting stage pixels (`0`).
            let face = wgpu::StencilFaceState {
                compare: wgpu::CompareFunction::NotEqual,
                fail_op: wgpu::StencilOperation::Keep,
                depth_fail_op: wgpu::StencilOperation::Keep,
                pass_op: wgpu::StencilOperation::Keep,
            };
            wgpu::StencilState {
                front: face,
                back: face,
                read_mask: CHARA_STENCIL_BIT,
                write_mask: 0,
            }
        } else {
            wgpu::StencilState::default()
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sspl-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    // `GE::Blend` `0x2210222` (`renderBlendLowRezSSPL`):
                    // color = `One * Src + One * Dst`, alpha = `Zero * SrcA + One * DstA`.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil,
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            uniform,
            bind_group,
            has_stencil,
        }
    }

    /// Uploads active SSPL lights and additively lights opaque stage pixels in `color`.
    /// Call after [`SceneDepth::capture`] has captured the opaque scene depth, and after the
    /// water, the transparent stage and the effects: the game's pass runs at priority 52,
    /// behind the effect passes (47 to 49). It adds light by the opaque depth alone.
    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        scene: &SceneView,
        lights: &[DynamicPointLight],
    ) {
        let data = SsplUniform::build(scene.view, scene.projection, lights);
        if data.light_count() == 0 {
            return;
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sspl-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: self.has_stencil.then_some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        if self.has_stencil {
            pass.set_stencil_reference(CHARA_STENCIL_BIT);
        }
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec3, Vec4};

    #[test]
    fn sspl_uniform_filters_scales_and_caps_at_15() {
        let view =
            glam::camera::lh::view::look_at_mat4(Vec3::new(0.0, 2.0, -5.0), Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::lh::proj::directx::perspective(0.7, 16.0 / 9.0, 0.1, 5000.0);

        let mut lights = Vec::new();
        // Chara-only light (bit 1 unset) must be skipped.
        lights.push(DynamicPointLight {
            position: Vec3::new(0.0, 1.0, 0.0),
            diffuse: Vec4::new(1.0, 0.0, 0.0, 5.0),
            specular: Vec4::ZERO,
            attenuation_start: 0.0,
            attenuation_end: 10.0,
            enable_mask: 0x1,
        });
        // Add 20 stage lights; only 15 must fit.
        for i in 0..20 {
            lights.push(DynamicPointLight {
                position: Vec3::new(i as f32, 1.0, 0.0),
                diffuse: Vec4::new(0.5, 1.0, 0.25, 2.0),
                specular: Vec4::ZERO,
                attenuation_start: 1.0,
                attenuation_end: 5.0,
                enable_mask: 0x2,
            });
        }

        let u = SsplUniform::build(view, proj, &lights);
        assert_eq!(u.light_count(), MAX_SSPL_LIGHTS);

        // Light 0: alpha = 2.0 * 0.4 = 0.8 -> rgb = (0.4, 0.8, 0.2), attn1 = 5.0.
        assert!((u.colors[0][0] - 0.4).abs() < 1e-6);
        assert!((u.colors[0][1] - 0.8).abs() < 1e-6);
        assert!((u.colors[0][2] - 0.2).abs() < 1e-6);
        assert!((u.colors[0][3] - 5.0).abs() < 1e-6);

        // attn0 = 1.0 / (5.0 - 1.0) = 0.25.
        assert!((u.positions[0][3] - 0.25).abs() < 1e-6);
        let expected_vp = view.transform_point3(Vec3::new(0.0, 1.0, 0.0));
        assert!((Vec3::from_slice(&u.positions[0][..3]) - expected_vp).length() < 1e-5);
    }

    #[test]
    fn sspl_view_pos_reconstruction_matches_projection() {
        let proj = glam::camera::lh::proj::directx::perspective(0.7, 1.5, 0.1, 5000.0);
        let u = SsplUniform::build(Mat4::IDENTITY, proj, &[]);
        let sample = Vec3::new(2.5, -1.25, 12.0);
        let clip = proj * sample.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        let v = 1.0 - ndc.z;
        let view_z = u.depth_decode[2] / (1.0 - (v - u.depth_decode[1]) / u.depth_decode[0]);
        let reconstructed = Vec3::new(ndc.x * u.inv_proj[0], ndc.y * u.inv_proj[1], 1.0) * view_z;
        assert!((reconstructed - sample).length() < 1e-3);
    }
}
