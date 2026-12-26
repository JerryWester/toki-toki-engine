//! The depth of the solid scene, for shaders that need to know what lies
//! behind them: water fades out where the ground comes close to its surface.
//!
//! The shaders turn a stored value `v` back into a distance with
//! `z / (1 - (v - y) / x)`, where `(x, y, z)` is `g_vParam0`
//! (`Plane_Water_HL_BM_S`). Depth buffers cannot be read with a smoothing
//! sampler, so the engine stores one minus the depth in a half-float image,
//! which keeps far distances precise, and picks the parameter to match.

use glam::{Mat4, Vec4};

/// Size of the image. The shaders address it by screen fraction, so it does
/// not have to follow the window.
const SIZE: (u32, u32) = (1920, 1080);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// The image and the pipeline that fills it. Clones share both.
#[derive(Clone)]
pub struct SceneDepth {
    pub(crate) view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
}

impl SceneDepth {
    pub fn new(device: &wgpu::Device) -> Self {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("scene-depth"),
                size: wgpu::Extent3d {
                    width: SIZE.0,
                    height: SIZE.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene-depth"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/scene_depth.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene-depth"),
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
                targets: &[Some(FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { view, pipeline }
    }

    /// Copies what `depth` holds so far. It needs `TEXTURE_BINDING` usage.
    pub fn capture(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
    ) {
        let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene-depth"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene-depth-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &source, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Copy of the rendered scene color before translucent VFX draw, bound to
/// `Texture_SamplerCurrentScene` for `ScreenRefract`, `T1_VFX_MTN_REFRACT`,
/// `T1_VFX_TRC_RI`, and `ParticleRefract`.
#[derive(Clone)]
pub struct SceneColor {
    pub(crate) view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

impl SceneColor {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("scene-color-copy"),
                size: wgpu::Extent3d {
                    width: SIZE.0,
                    height: SIZE.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene-color-copy"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/scene_color.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene-color-copy"),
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("scene-color-copy-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            view,
            pipeline,
            sampler,
        }
    }

    /// Blits the current scene color target (`TEXTURE_BINDING`) into [`Self::view`].
    pub fn capture(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
    ) {
        let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene-color-copy"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene-color-copy-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &source, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// `g_vParam0` for the image, under a left-handed perspective projection.
pub(crate) fn decode_parameter(projection: Mat4) -> Vec4 {
    // depth = a + b / distance, so distance = -b / (a - 1 + v).
    let (a, b) = (projection.z_axis.z, projection.w_axis.z);
    // 1 - (v - y) / x must equal that divisor.
    Vec4::new(-1.0, 2.0 - a, -b, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn stored_depth_decodes_to_distance() {
        let projection = glam::camera::lh::proj::directx::perspective(0.7, 1.5, 0.1, 5000.0);
        let p = decode_parameter(projection);
        for distance in [0.5_f32, 10.0, 300.0] {
            let v = 1.0 - projection.project_point3(Vec3::Z * distance).z;
            let decoded = p.z / (1.0 - (v - p.y) / p.x);
            assert!(
                (decoded - distance).abs() < distance * 0.01,
                "{distance}: {decoded}"
            );
        }
    }
}
