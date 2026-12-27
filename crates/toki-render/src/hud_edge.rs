//! The yellow outline around the fighters while the player looks through the
//! scouter (`HUDCharaEdge` of the game's post-processing).
//!
//! A pixel gets the line when it is not on a fighter but one of the four
//! pixels some way beside it is. The line gets thinner with the distance. The
//! game knows the fighters' pixels from a picture of its own. Here they are
//! where the fighters changed the depth buffer, so a copy of it from before
//! they are drawn is all it needs.

use wgpu::util::DeviceExt;

const DEPTH_COPY: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const OUTLINE: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// The images, as large as the screen. They only exist once they are needed.
struct Images {
    size: (u32, u32),
    without_fighters: wgpu::TextureView,
    outline: wgpu::TextureView,
}

pub struct HudEdgePass {
    copy: wgpu::RenderPipeline,
    find: wgpu::RenderPipeline,
    merge: wgpu::RenderPipeline,
    images: Option<Images>,
}

impl HudEdgePass {
    /// `format` is that of the view that [`Self::merge`] draws on.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hud-edge"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hud_edge.wgsl").into()),
        });
        let pipeline = |entry_point, target: wgpu::ColorTargetState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("hud-edge"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(target)],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            copy: pipeline("fs_copy_depth", DEPTH_COPY.into()),
            find: pipeline("fs_outline", OUTLINE.into()),
            merge: pipeline(
                "fs_merge",
                wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                },
            ),
            images: None,
        }
    }

    /// Before the fighters are drawn. `depth` needs `TEXTURE_BINDING` usage.
    pub fn before_fighters(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        if self.images.as_ref().is_none_or(|i| i.size != size) {
            self.images = Some(Images {
                size,
                without_fighters: image(device, size, DEPTH_COPY),
                outline: image(device, size, OUTLINE),
            });
        }
        let Some(images) = &self.images else { return };
        let depth = wgpu::BindingResource::TextureView(depth);
        let group = bind_group(device, &self.copy, &[(0, depth)]);
        draw(encoder, &self.copy, &group, &images.without_fighters, true);
    }

    /// Finds the outline, once the fighters are drawn and before anything else
    /// writes depth. `near` and `far` are the camera's.
    pub fn after_fighters(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        (near, far): (f32, f32),
    ) {
        let Some(images) = &self.images else { return };
        let lens = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hud-edge-lens"),
            contents: bytemuck::bytes_of(&[near, far, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let entries = [
            (0, wgpu::BindingResource::TextureView(depth)),
            (
                1,
                wgpu::BindingResource::TextureView(&images.without_fighters),
            ),
            (2, lens.as_entire_binding()),
        ];
        let group = bind_group(device, &self.find, &entries);
        draw(encoder, &self.find, &group, &images.outline, true);
    }

    /// Draws the outline over the finished picture.
    pub fn merge(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let Some(images) = &self.images else { return };
        let outline = wgpu::BindingResource::TextureView(&images.outline);
        let group = bind_group(device, &self.merge, &[(3, outline)]);
        draw(encoder, &self.merge, &group, target, false);
    }
}

fn image(
    device: &wgpu::Device,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hud-edge"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn bind_group(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    entries: &[(u32, wgpu::BindingResource)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = entries
        .iter()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: resource.clone(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hud-edge"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

/// Fills `target`, on top of what is there unless `is_new`.
fn draw(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    target: &wgpu::TextureView,
    is_new: bool,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("hud-edge-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: if is_new {
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                } else {
                    wgpu::LoadOp::Load
                },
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
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}
