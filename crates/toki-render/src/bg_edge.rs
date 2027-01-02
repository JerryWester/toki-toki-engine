//! The ink outlines of a stage and what the game calls "HDR Filter".
//!
//! Both are one step of the game (`taskProcBgEdgeLine` of `GameRenderPass`),
//! which comes once the solid stage, the sky and the fighters are drawn, and
//! before water, glass and effects. The option only picks a shader that also
//! makes the colors stronger and the picture sharper. Each stage has its own
//! numbers for that ([`SpmEdgeLine`]), and some have no outlines or no filter.
//!
//! `taskProcBgEdgeLineMask` notes before where fighters are, by the stencil bit
//! they leave. They keep their colors and get no lines.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use toki_formats::spm::{SpmEdgeKind, SpmEdgeLine};

use crate::DEPTH_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::scene_depth;
use crate::sspl::CHARA_STENCIL_BIT;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct BgEdgeUniform {
    color: [f32; 4],
    offset: [f32; 4],
    levels: [f32; 4],
    filter: [f32; 4],
    blur: [f32; 4],
    fade: [f32; 4],
    depth_decode: [f32; 4],
}

impl BgEdgeUniform {
    /// Nothing if the stage has no outlines. Then it has no filter either.
    fn new(
        line: &SpmEdgeLine,
        hdr_filter: bool,
        projection: Mat4,
        (width, height): (u32, u32),
    ) -> Option<Self> {
        if !line.enabled {
            return None;
        }
        let has_haze = line.kind == SpmEdgeKind::Haze;
        // `DrawRectangleOffsetUVEdge`: the width is in pixels of such a screen.
        let wide = width as f32 / height.max(1) as f32 > 1.5;
        let (r, filter) = (line.color, &line.filter);
        let number = |yes| f32::from(u8::from(yes));
        Some(Self {
            color: [r[0], r[1], r[2], line.strength],
            offset: [
                line.width / 1280.0,
                line.width / if wide { 720.0 } else { 960.0 },
                number(line.kind == SpmEdgeKind::Darken),
                0.0,
            ],
            levels: [
                filter.black,
                filter.white,
                filter.saturation,
                filter.contrast,
            ],
            filter: [
                filter.sharpen,
                // The game has no shader with the haze alone.
                number(has_haze || (hdr_filter && filter.enabled)),
                number(has_haze),
                0.0,
            ],
            blur: [line.haze.blur, line.haze.range[0], line.haze.range[1], 0.0],
            fade: [line.haze.fade[0], line.haze.fade[1], 0.0, 0.0],
            depth_decode: scene_depth::decode_parameter(projection).to_array(),
        })
    }
}

pub struct BgEdgePass {
    fighters: wgpu::RenderPipeline,
    stage: wgpu::RenderPipeline,
    draw: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    size: (u32, u32),
    /// A copy of the scene that knows where the fighters are.
    copy: wgpu::TextureView,
}

impl BgEdgePass {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/bg_edge.wgsl"));
        let pipeline = |entry, depth_stencil, write_mask| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("bg-edge"),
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
                        blend: None,
                        write_mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let where_stencil = |compare| {
            let face = wgpu::StencilFaceState {
                compare,
                fail_op: wgpu::StencilOperation::Keep,
                depth_fail_op: wgpu::StencilOperation::Keep,
                pass_op: wgpu::StencilOperation::Keep,
            };
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState {
                    front: face,
                    back: face,
                    read_mask: CHARA_STENCIL_BIT,
                    write_mask: 0,
                },
                bias: wgpu::DepthBiasState::default(),
            })
        };
        let all = wgpu::ColorWrites::ALL;
        Self {
            fighters: pipeline(
                "fs_fighters",
                where_stencil(wgpu::CompareFunction::Equal),
                all,
            ),
            stage: pipeline(
                "fs_stage",
                where_stencil(wgpu::CompareFunction::NotEqual),
                all,
            ),
            draw: pipeline("fs_main", None, wgpu::ColorWrites::COLOR),
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("bg-edge"),
                size: std::mem::size_of::<BgEdgeUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("bg-edge"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            size: (width, height),
            copy: create_copy(device, width, height),
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.size = (width, height);
        self.copy = create_copy(device, width, height);
    }

    /// Changes what is in `scene` so far, if the stage asks for it. `depth`
    /// has the stencil, and `depth_only` is the same without.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        depth_only: &wgpu::TextureView,
        line: &SpmEdgeLine,
        hdr_filter: bool,
        projection: Mat4,
    ) {
        let Some(uniform) = BgEdgeUniform::new(line, hdr_filter, projection, self.size) else {
            return;
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bg-edge-mask"),
            color_attachments: &[Some(attachment(
                &self.copy,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            ))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            ..Default::default()
        });
        pass.set_stencil_reference(CHARA_STENCIL_BIT);
        for pipeline in [&self.fighters, &self.stage] {
            let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bg-edge-mask"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(scene),
                }],
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &source, &[]);
            pass.draw(0..3, 0..1);
        }
        drop(pass);

        let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bg-edge"),
            layout: &self.draw.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.copy),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth_only),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bg-edge"),
            color_attachments: &[Some(attachment(scene, wgpu::LoadOp::Load))],
            ..Default::default()
        });
        pass.set_pipeline(&self.draw);
        pass.set_bind_group(0, &source, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn attachment(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
        depth_slice: None,
    }
}

fn create_copy(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("bg-edge-copy"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uniform(line: &SpmEdgeLine, hdr_filter: bool) -> Option<BgEdgeUniform> {
        let projection = glam::camera::lh::proj::directx::perspective(1.0, 1.5, 0.1, 5000.0);
        BgEdgeUniform::new(line, hdr_filter, projection, (1920, 1080))
    }

    #[test]
    fn the_stage_and_the_player_both_have_to_want_the_filter() {
        let mut line = SpmEdgeLine {
            enabled: true,
            ..SpmEdgeLine::default()
        };
        let has_filter = |line: &SpmEdgeLine, on| uniform(line, on).unwrap().filter[1] > 0.0;
        assert!(!has_filter(&line, true));
        line.filter.enabled = true;
        assert!(has_filter(&line, true) && !has_filter(&line, false));
        // The shader with the haze has it built in.
        line.kind = SpmEdgeKind::Haze;
        assert!(has_filter(&line, false));
        line.enabled = false;
        assert_eq!(uniform(&line, true), None);
    }
}
