//! The glowing outline that some auras and moves put around a fighter (`EffectEdge` of the game's
//! `Common::Scene`).
//!
//! The game draws it in the task "Low Rez Vfx Edge" with the technique `EDGELINE_VFX`: a pixel
//! beside a fighter takes the color of the fighters four pixels away in eight directions. It goes
//! into the small picture that is blurred and laid over the scene, see `low_rez.rs`. The game
//! notes in a picture of its own which fighter each pixel shows. Here the fighters leave their
//! number in the stencil buffer, below [`CHARA_STENCIL_BIT`].

use wgpu::util::DeviceExt;

use crate::DEPTH_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::sspl::CHARA_STENCIL_BIT;

/// As the shader uses it: color times strength, and alpha where a fighter is.
const MAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The stencil bits for the number of a fighter. Craters count in them later, so they are 0 again
/// once the map is made.
const NUMBER_BITS: u32 = CHARA_STENCIL_BIT - 1;

/// What a fighter with this number is drawn with. 0 is for all without an outline.
pub fn stencil_reference(number: u32) -> u32 {
    CHARA_STENCIL_BIT | (number & NUMBER_BITS)
}

pub struct CharaEdgePass {
    /// Marks the pixels of all fighters.
    mark: wgpu::RenderPipeline,
    /// Adds the color of one.
    color: wgpu::RenderPipeline,
    glow: wgpu::RenderPipeline,
    map: Option<((u32, u32), wgpu::TextureView)>,
}

impl CharaEdgePass {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/chara_edge.wgsl"));
        let pipeline = |entry, targets: &[Option<wgpu::ColorTargetState>], stencil| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("chara-edge"),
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
                    targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil,
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let equal = |read_mask, write_mask| {
            let face = wgpu::StencilFaceState {
                compare: wgpu::CompareFunction::Equal,
                fail_op: wgpu::StencilOperation::Keep,
                depth_fail_op: wgpu::StencilOperation::Keep,
                pass_op: wgpu::StencilOperation::Zero,
            };
            wgpu::StencilState {
                front: face,
                back: face,
                read_mask,
                write_mask,
            }
        };
        let map = [Some(MAP_FORMAT.into())];
        let added = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let picture = |blend, write_mask| {
            Some(wgpu::ColorTargetState {
                format: SCENE_FORMAT,
                blend,
                write_mask,
            })
        };
        let glow = [
            picture(
                Some(wgpu::BlendState {
                    color: added,
                    alpha: added,
                }),
                wgpu::ColorWrites::ALL,
            ),
            picture(None, wgpu::ColorWrites::empty()),
        ];
        Self {
            mark: pipeline("fs_map", &map, equal(CHARA_STENCIL_BIT, 0)),
            color: pipeline("fs_map", &map, equal(0xff, NUMBER_BITS)),
            glow: pipeline("fs_glow", &glow, wgpu::StencilState::default()),
            map: None,
        }
    }

    /// Notes where the fighters are, once all are drawn. `colors` has the color times strength of
    /// the fighters with the numbers 1 and up.
    pub fn find_fighters(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        colors: &[[f32; 3]],
    ) {
        if self.map.as_ref().is_none_or(|m| m.0 != size) {
            self.map = Some((size, map_texture(device, size)));
        }
        let Some((_, map)) = &self.map else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("chara-edge-map"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: map,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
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
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let numbered = (1..).zip(colors.iter().copied());
        for (number, [r, g, b]) in std::iter::once((0, [0.0; 3])).chain(numbered) {
            let pipeline = if number == 0 { &self.mark } else { &self.color };
            let color = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("chara-edge-color"),
                contents: bytemuck::bytes_of(&[r, g, b, 1.0]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let group = bind_group(device, pipeline, 0, color.as_entire_binding());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.set_stencil_reference(stencil_reference(number));
            pass.draw(0..3, 0..1);
        }
    }

    /// Draws into the small picture (`SubScene::LowRezSmoke`).
    pub fn draw(&self, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>) {
        let Some((_, map)) = &self.map else { return };
        let map = wgpu::BindingResource::TextureView(map);
        pass.set_pipeline(&self.glow);
        pass.set_bind_group(0, &bind_group(device, &self.glow, 1, map), &[]);
        pass.draw(0..3, 0..1);
    }
}

fn map_texture(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("chara-edge-map"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: MAP_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn bind_group(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    binding: u32,
    resource: wgpu::BindingResource,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("chara-edge"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding, resource }],
    })
}
