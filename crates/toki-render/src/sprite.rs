//! Draws the sprites of `#EMS` layouts over the finished frame.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use toki_formats::dds::RgbaImage;
use toki_formats::ems::{Blend, Sprite};
use wgpu::util::DeviceExt;

/// Corners of the two triangles of a sprite.
const TRIANGLES: [usize; 6] = [0, 1, 2, 2, 1, 3];
/// Room for this many sprites at first; the buffer grows when needed.
const INITIAL_SPRITES: usize = 128;

/// The sampler that repeats in no direction, see [`sampler_index`].
const CLAMP_BOTH: usize = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SpriteUniform {
    screen: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct Vertex {
    /// In pixels from the top left.
    pub place: [f32; 2],
    pub uv: [f32; 2],
    /// The texture is multiplied with this,
    pub color: [f32; 4],
    /// and this is added.
    pub add: [f32; 4],
}

/// Triangles with one look.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mesh {
    pub texture: Option<usize>,
    pub repeats: bool,
    pub blend: Blend,
    pub vertices: Vec<Vertex>,
}

/// What a draw call can't change: the texture, the sampler and the pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    texture: usize,
    sampler: usize,
    pipeline: usize,
}

pub struct SpritePass {
    /// Opaque, alpha and additive.
    pipelines: [wgpu::RenderPipeline; 3],
    uniform_buffer: wgpu::Buffer,
    uniform_group: wgpu::BindGroup,
    /// The game's textures, then a white one for plain colours.
    textures: Vec<wgpu::BindGroup>,
    texture_layout: wgpu::BindGroupLayout,
    /// Indexed by [`sampler_index`].
    samplers: Vec<wgpu::BindGroup>,
    vertices: wgpu::Buffer,
    is_srgb: bool,
}

impl SpritePass {
    /// `format` is that of the views it draws on. The game blends its HUD in
    /// gamma space, so only a format without sRGB encoding looks exact.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        images: &[RgbaImage],
    ) -> Self {
        let entry = |visibility, ty| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty,
            count: None,
        };
        let layout = |label, entry| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[entry],
            })
        };
        let uniform_layout = layout(
            "sprite-uniform-layout",
            entry(
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
        );
        let texture_layout = layout(
            "sprite-texture-layout",
            entry(
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
        );
        let sampler_layout = layout(
            "sprite-sampler-layout",
            entry(
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
        );
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprite-uniform-buffer"),
            size: std::mem::size_of::<SpriteUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_group = bind_one(device, &uniform_layout, uniform_buffer.as_entire_binding());

        let upload = |width: u32, height: u32, rgba: &[u8]| {
            let texture = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("sprite-texture"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                rgba,
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            bind_one(
                device,
                &texture_layout,
                wgpu::BindingResource::TextureView(&view),
            )
        };
        let mut textures: Vec<_> = images
            .iter()
            .map(|i| upload(i.width, i.height, &i.mips[0]))
            .collect();
        textures.push(upload(1, 1, &[255; 4]));

        let samplers = (0..8)
            .map(|index| {
                let address = |bit: usize| {
                    if index & bit != 0 {
                        wgpu::AddressMode::ClampToEdge
                    } else {
                        wgpu::AddressMode::Repeat
                    }
                };
                let filter = if index & 4 != 0 {
                    wgpu::FilterMode::Nearest
                } else {
                    wgpu::FilterMode::Linear
                };
                let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("sprite-sampler"),
                    address_mode_u: address(1),
                    address_mode_v: address(2),
                    mag_filter: filter,
                    min_filter: filter,
                    ..Default::default()
                });
                bind_one(
                    device,
                    &sampler_layout,
                    wgpu::BindingResource::Sampler(&sampler),
                )
            })
            .collect();

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sprite-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sprite.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprite-pipeline-layout"),
            bind_group_layouts: &[
                Some(&uniform_layout),
                Some(&texture_layout),
                Some(&sampler_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = |dst_factor: wgpu::BlendFactor, src_factor: wgpu::BlendFactor| {
            let color = wgpu::BlendComponent {
                src_factor,
                dst_factor,
                operation: wgpu::BlendOperation::Add,
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sprite-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4
                        ],
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color,
                            alpha: color,
                        }),
                        // The frame stays opaque.
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::BlendFactor::{One, OneMinusSrcAlpha, SrcAlpha, Zero};
        Self {
            pipelines: [
                pipeline(Zero, One),
                pipeline(OneMinusSrcAlpha, SrcAlpha),
                pipeline(One, SrcAlpha),
            ],
            uniform_buffer,
            uniform_group,
            textures,
            texture_layout,
            samplers,
            vertices: vertex_buffer(device, INITIAL_SPRITES * TRIANGLES.len()),
            is_srgb: format.has_srgb_suffix(),
        }
    }

    /// Takes this picture for the texture with this number from now on.
    pub fn set_texture(&mut self, device: &wgpu::Device, index: usize, view: &wgpu::TextureView) {
        let resource = wgpu::BindingResource::TextureView(view);
        self.textures[index] = bind_one(device, &self.texture_layout, resource);
    }

    /// Draws sprites on `target`, a view of `size` pixels, in this order.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        (width, height): (u32, u32),
        sprites: &[Sprite],
    ) {
        let vertices: Vec<Vertex> = sprites.iter().flat_map(vertices).collect();
        let white = self.textures.len() - 1;
        let batches = batches(sprites, white).into_iter().map(|(look, range)| {
            let vertex = |sprite: usize| (sprite * TRIANGLES.len()) as u32;
            (look, vertex(range.start)..vertex(range.end))
        });
        let batches: Vec<_> = batches.collect();
        self.draw_vertices(
            device,
            queue,
            encoder,
            target,
            [width, height],
            &vertices,
            &batches,
        );
    }

    /// Draws meshes on `target`, a view of `size` pixels, in this order.
    pub(crate) fn draw_meshes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        (width, height): (u32, u32),
        meshes: &[Mesh],
    ) {
        let white = self.textures.len() - 1;
        let mut vertices: Vec<Vertex> = Vec::new();
        let mut batches: Vec<(Look, Range<u32>)> = Vec::new();
        for mesh in meshes {
            let look = Look {
                texture: mesh.texture.map_or(white, |t| t.min(white)),
                sampler: if mesh.repeats { 0 } else { CLAMP_BOTH },
                pipeline: pipeline_index(mesh.blend),
            };
            let start = vertices.len() as u32;
            vertices.extend(&mesh.vertices);
            let end = vertices.len() as u32;
            match batches.last_mut() {
                Some((last, range)) if *last == look => range.end = end,
                _ => batches.push((look, start..end)),
            }
        }
        self.draw_vertices(
            device,
            queue,
            encoder,
            target,
            [width, height],
            &vertices,
            &batches,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_vertices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        [width, height]: [u32; 2],
        vertices: &[Vertex],
        batches: &[(Look, Range<u32>)],
    ) {
        if vertices.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(vertices);
        if self.vertices.size() < bytes.len() as u64 {
            self.vertices = vertex_buffer(device, vertices.len().next_power_of_two());
        }
        queue.write_buffer(&self.vertices, 0, bytes);
        let uniform = SpriteUniform {
            screen: [
                width as f32,
                height as f32,
                f32::from(u8::from(self.is_srgb)),
                0.0,
            ],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sprite-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.uniform_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        for (look, range) in batches {
            pass.set_pipeline(&self.pipelines[look.pipeline]);
            pass.set_bind_group(1, &self.textures[look.texture], &[]);
            pass.set_bind_group(2, &self.samplers[look.sampler], &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

fn bind_one(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resource: wgpu::BindingResource,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sprite-bind-group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource,
        }],
    })
}

fn sampler_index(sprite: &Sprite) -> usize {
    let [u, v] = sprite.clamp;
    usize::from(u) | usize::from(v) << 1 | usize::from(sprite.point) << 2
}

fn pipeline_index(blend: Blend) -> usize {
    match blend {
        Blend::Opaque => 0,
        Blend::Alpha | Blend::Other => 1,
        Blend::Add => 2,
    }
}

/// Runs of sprites that one call can draw.
fn batches(sprites: &[Sprite], white: usize) -> Vec<(Look, Range<usize>)> {
    let mut batches: Vec<(Look, Range<usize>)> = Vec::new();
    for (i, sprite) in sprites.iter().enumerate() {
        let look = Look {
            texture: sprite.texture.map_or(white, |t| t.min(white)),
            sampler: sampler_index(sprite),
            pipeline: pipeline_index(sprite.blend),
        };
        match batches.last_mut() {
            Some((last, range)) if *last == look => range.end = i + 1,
            _ => batches.push((look, i..i + 1)),
        }
    }
    batches
}

fn vertices(sprite: &Sprite) -> [Vertex; 6] {
    let [left, top, right, bottom] = sprite.uv;
    let uv = [[left, top], [right, top], [left, bottom], [right, bottom]];
    let [red, green, blue, share] = sprite.fade;
    TRIANGLES.map(|corner| {
        let [r, g, b, a] = sprite.colors[corner];
        let [r, g, b] = [r, g, b].map(|v| v * (1.0 - share));
        let [red, green, blue] = [red, green, blue].map(|v| v * share);
        Vertex {
            place: sprite.corners[corner],
            uv: uv[corner],
            color: [r, g, b, a],
            add: [red, green, blue, 0.0],
        }
    })
}

fn vertex_buffer(device: &wgpu::Device, vertices: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sprite-vertex-buffer"),
        size: (vertices * std::mem::size_of::<Vertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_with_the_same_look_share_a_call() {
        let sprite = |texture, blend, clamp| Sprite {
            corners: [[0.0; 2]; 4],
            z: 0.0,
            texture,
            uv: [0.0, 0.0, 1.0, 1.0],
            clamp: [clamp; 2],
            point: false,
            colors: [[1.0; 4]; 4],
            fade: [0.0; 4],
            blend,
        };
        let sprites = [
            sprite(Some(1), Blend::Alpha, true),
            sprite(Some(1), Blend::Alpha, true),
            sprite(Some(1), Blend::Add, true),
            sprite(None, Blend::Add, false),
            sprite(Some(1), Blend::Alpha, true),
        ];
        let batches = batches(&sprites, 7);
        let found: Vec<_> = batches
            .iter()
            .map(|(l, r)| (l.texture, l.sampler, l.pipeline, r.clone()))
            .collect();
        assert_eq!(
            found,
            [
                (1, 3, 1, 0..2),
                (1, 3, 2, 2..3),
                (7, 0, 2, 3..4),
                (1, 3, 1, 4..5),
            ]
        );
    }
}
