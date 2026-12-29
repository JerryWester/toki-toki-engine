//! Adds the scenery on screen to the floor reflection.
//!
//! A stage's `REF*` objects hold little more than its sky. The buildings and
//! props in a mirror floor come from a second step, which follows
//! `SSReflectionScreen` and its passes in `render_pass_x64.dll`
//! (`SS Reflection Image`, `Blur` and `Merge`, set up at 0x180027fe0): from
//! each floor pixel, step up the screen to where the mirrored view ray meets
//! something already drawn, at 640x360, and blend that over the reflection
//! image. What is off screen or hidden is not reflected.
//!
//! Measured in a video of the game rather than traced: the image shows at half
//! strength, and leaves out fighters and the distant backdrop.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use crate::camera::SceneView;
use crate::post::SCENE_FORMAT;
use crate::reflection::ReflectionMap;

const SIZE: (u32, u32) = (640, 360);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct TraceUniform {
    plane: [f32; 4],
    lens: [f32; 4],
}

impl TraceUniform {
    fn new(scene: &SceneView) -> Self {
        let p = scene.projection;
        let up = scene.view.transform_vector3(Vec3::Y);
        Self {
            plane: up.extend(scene.eye.y).into(),
            lens: [1.0 / p.x_axis.x, 1.0 / p.y_axis.y, p.z_axis.z, p.w_axis.z],
        }
    }
}

pub struct ScreenReflection {
    trace: wgpu::RenderPipeline,
    merge: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    traced: wgpu::TextureView,
    sampler: Option<wgpu::Sampler>,
    merge_source: wgpu::BindGroup,
}

impl ScreenReflection {
    /// `enhanced`: as with the game's "Enhanced Graphics" on.
    pub fn new(device: &wgpu::Device, enhanced: bool) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("screen-reflection"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/screen_reflection.wgsl").into()),
        });
        let pipeline = |entry, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: SCENE_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let trace = pipeline(
            if enhanced {
                "fs_trace_enhanced"
            } else {
                "fs_trace"
            },
            None,
        );
        let merge = pipeline(
            if enhanced {
                "fs_merge_enhanced"
            } else {
                "fs_merge"
            },
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let traced = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("screen-reflection"),
                size: wgpu::Extent3d {
                    width: SIZE.0,
                    height: SIZE.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SCENE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("screen-reflection-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let merge_source = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("screen-reflection-merge"),
            layout: &merge.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&traced),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        Self {
            trace,
            merge,
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("screen-reflection"),
                size: std::mem::size_of::<TraceUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            traced,
            sampler: enhanced.then_some(sampler),
            merge_source,
        }
    }

    /// Mirrors what `color` and `depth` hold so far into `map`. Both need
    /// `TEXTURE_BINDING` usage.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        map: &ReflectionMap,
        scene: &SceneView,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&TraceUniform::new(scene)),
        );
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: self.uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(depth),
            },
        ];
        entries.extend(self.sampler.as_ref().map(|s| wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::Sampler(s),
        }));
        let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("screen-reflection-trace"),
            layout: &self.trace.get_bind_group_layout(0),
            entries: &entries,
        });
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        for (pipeline, source, target, load) in [
            (&self.trace, &source, &self.traced, clear),
            (
                &self.merge,
                &self.merge_source,
                &map.view,
                wgpu::LoadOp::Load,
            ),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("screen-reflection-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    #[test]
    fn shaders_are_valid() {
        for source in [
            include_str!("shaders/screen_reflection.wgsl"),
            include_str!("shaders/scene_depth.wgsl"),
        ] {
            let module = naga::front::wgsl::parse_str(source).unwrap();
            Validator::new(ValidationFlags::all(), Capabilities::empty())
                .validate(&module)
                .unwrap();
        }
    }
}
