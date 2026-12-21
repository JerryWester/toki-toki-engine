//! GPU resources and draw submission for stages assembled from game archives.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use toki_formats::dds::RgbaImage;
use toki_formats::stage::{BlendMode, StageAsset, StageTexture};
use wgpu::util::DeviceExt;

const FLAG_UNLIT: u32 = 1;
const FLAG_ALPHA_TEST: u32 = 2;
const FLAG_VERTEX_COLOR: u32 = 4;
const FLAG_LIGHTMAP: u32 = 8;
const FLAG_ADDITIVE: u32 = 16;
const FLAG_OPAQUE: u32 = 32;
const FLAG_REFLECTION: u32 = 64;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GpuVertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    uv2: [f32; 2],
    color: [u8; 4],
}

impl GpuVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x2,
        4 => Unorm8x4,
    ];

    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GpuMaterial {
    tile: [f32; 4],
    scroll: [f32; 4],
    flags: [u32; 4],
    /// x: alpha test reference.
    alpha: [f32; 4],
}

#[cfg(test)]
pub(crate) const GPU_MATERIAL_SIZE: usize = std::mem::size_of::<GpuMaterial>();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    ReflectionOpaque,
    ReflectionBlend,
    ReflectionAdditive,
    ReflectionSubtract,
    FloorVeil,
    MainOpaque,
    MainBlend,
    MainAdditive,
    MainSubtract,
}

struct DrawCall {
    layer: Layer,
    bind_group: wgpu::BindGroup,
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
    center: Vec3,
}

/// Uploaded stage ready for rendering.
pub struct StageGpu {
    opaque_pipeline: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    additive_pipeline: wgpu::RenderPipeline,
    subtract_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    draws: Vec<DrawCall>,
    _textures: Vec<wgpu::Texture>,
    _buffers: Vec<wgpu::Buffer>,
}

impl StageGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera_bgl: &wgpu::BindGroupLayout,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        stage: &StageAsset,
    ) -> Self {
        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-material-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stage.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-pipeline-layout"),
            bind_group_layouts: &[Some(camera_bgl), Some(&material_bgl)],
            immediate_size: 0,
        });

        let make_pipeline = |label: &str, blend: Option<wgpu::BlendState>, depth_write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(GpuVertex::layout())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    // Source winding conventions vary per asset; draw both faces.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let opaque_pipeline = make_pipeline("stage-opaque", None, true);
        let blend_pipeline =
            make_pipeline("stage-blend", Some(wgpu::BlendState::ALPHA_BLENDING), false);
        let additive_pipeline = make_pipeline(
            "stage-additive",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            }),
            false,
        );
        // Eva BLEND_SUB: dst - src * src_alpha (the shader premultiplies by alpha).
        let subtract_pipeline = make_pipeline(
            "stage-subtract",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::ReverseSubtract,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            false,
        );

        // Textures (plus a 1×1 white fallback at the end).
        let mut textures: Vec<wgpu::Texture> = stage
            .textures
            .iter()
            .map(|tex| upload_texture(device, queue, tex))
            .collect();
        let white = upload_texture(
            device,
            queue,
            &StageTexture {
                image: RgbaImage {
                    width: 1,
                    height: 1,
                    mips: vec![vec![255, 255, 255, 255]],
                },
                srgb: true,
            },
        );
        textures.push(white);
        let white_index = textures.len() - 1;
        let views: Vec<wgpu::TextureView> = textures
            .iter()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
            .collect();

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });

        let mut vertices: Vec<GpuVertex> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut draws = Vec::with_capacity(stage.draws.len());
        let mut buffers = Vec::with_capacity(stage.draws.len());

        for d in &stage.draws {
            let base_vertex = vertices.len() as i32;
            let first_index = indices.len() as u32;
            vertices.extend(d.vertices.iter().map(|v| GpuVertex {
                position: v.position,
                normal: v.normal,
                uv: v.uv,
                uv2: v.uv2,
                color: v.color,
            }));
            indices.extend_from_slice(&d.indices);

            let m = &d.material;
            let layer = if m.is_floor_veil {
                Layer::FloorVeil
            } else if m.is_reflection {
                match m.blend {
                    BlendMode::Opaque | BlendMode::AlphaTest => Layer::ReflectionOpaque,
                    BlendMode::AlphaBlend => Layer::ReflectionBlend,
                    BlendMode::Additive => Layer::ReflectionAdditive,
                    BlendMode::Subtract => Layer::ReflectionSubtract,
                }
            } else {
                match m.blend {
                    BlendMode::Opaque | BlendMode::AlphaTest => Layer::MainOpaque,
                    BlendMode::AlphaBlend => Layer::MainBlend,
                    BlendMode::Additive => Layer::MainAdditive,
                    BlendMode::Subtract => Layer::MainSubtract,
                }
            };

            let mut flags = 0;
            if m.unlit {
                flags |= FLAG_UNLIT;
            }
            if m.blend == BlendMode::AlphaTest {
                flags |= FLAG_ALPHA_TEST;
            }
            if m.blend == BlendMode::Opaque {
                flags |= FLAG_OPAQUE;
            }
            if matches!(m.blend, BlendMode::Additive | BlendMode::Subtract) {
                flags |= FLAG_ADDITIVE;
            }
            if m.use_vertex_color {
                flags |= FLAG_VERTEX_COLOR;
            }
            if m.lightmap.is_some() {
                flags |= FLAG_LIGHTMAP;
            }
            if m.is_reflection {
                flags |= FLAG_REFLECTION;
            }

            let uniform = GpuMaterial {
                tile: [m.uv_tile[0], m.uv_tile[1], m.uv2_tile[0], m.uv2_tile[1]],
                scroll: [m.uv_scroll[0], m.uv_scroll[1], m.opacity, m.lightmap_scale],
                flags: [flags, 0, 0, 0],
                alpha: [m.alpha_test_ref, 0.0, 0.0, 0.0],
            };
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stage-material"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let albedo = &views[m.albedo.unwrap_or(white_index)];
            let lightmap = &views[m.lightmap.unwrap_or(white_index)];
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("stage-material-bg"),
                layout: &material_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(albedo),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(lightmap),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            buffers.push(buffer);

            draws.push(DrawCall {
                layer,
                bind_group,
                first_index,
                index_count: d.indices.len() as u32,
                base_vertex,
                center: (Vec3::from(d.bounds_min) + Vec3::from(d.bounds_max)) * 0.5,
            });
        }

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stage-vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stage-indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        log::info!(
            "Uploaded stage {}: {} draws, {} vertices, {} triangles, {} textures",
            stage.code,
            draws.len(),
            vertices.len(),
            indices.len() / 3,
            stage.textures.len()
        );

        Self {
            opaque_pipeline,
            blend_pipeline,
            additive_pipeline,
            subtract_pipeline,
            vertex_buffer,
            index_buffer,
            draws,
            _textures: textures,
            _buffers: buffers,
        }
    }

    fn bind_geometry<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    }

    fn draw_layer<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, layer: Layer) {
        for d in self.draws.iter().filter(|d| d.layer == layer) {
            pass.set_bind_group(1, &d.bind_group, &[]);
            pass.draw_indexed(d.first_index..d.first_index + d.index_count, d.base_vertex, 0..1);
        }
    }

    /// Draws the mirrored reflection layer, misty floor veil, and main opaque geometry.
    pub fn draw_opaque<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        camera_bg: &'a wgpu::BindGroup,
        eye: Vec3,
    ) {
        self.bind_geometry(pass);
        pass.set_bind_group(0, camera_bg, &[]);

        // 1. Planar reflection below y = -0.02.
        pass.set_pipeline(&self.opaque_pipeline);
        self.draw_layer(pass, Layer::ReflectionOpaque);

        let mut ref_blended: Vec<&DrawCall> = self
            .draws
            .iter()
            .filter(|d| d.layer == Layer::ReflectionBlend)
            .collect();
        ref_blended.sort_by(|a, b| {
            b.center
                .distance_squared(eye)
                .total_cmp(&a.center.distance_squared(eye))
        });
        pass.set_pipeline(&self.blend_pipeline);
        for d in ref_blended {
            pass.set_bind_group(1, &d.bind_group, &[]);
            pass.draw_indexed(d.first_index..d.first_index + d.index_count, d.base_vertex, 0..1);
        }

        pass.set_pipeline(&self.additive_pipeline);
        self.draw_layer(pass, Layer::ReflectionAdditive);
        pass.set_pipeline(&self.subtract_pipeline);
        self.draw_layer(pass, Layer::ReflectionSubtract);

        // 2. Translucent mist veil at y = -0.02 softening the mirror reflection.
        pass.set_pipeline(&self.blend_pipeline);
        self.draw_layer(pass, Layer::FloorVeil);

        // 3. Above-ground solid stage geometry.
        pass.set_pipeline(&self.opaque_pipeline);
        self.draw_layer(pass, Layer::MainOpaque);
    }

    /// Draws above-ground blended geometry back-to-front, then additive geometry.
    pub fn draw_transparent<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        camera_bg: &'a wgpu::BindGroup,
        eye: Vec3,
    ) {
        let mut blended: Vec<&DrawCall> = self
            .draws
            .iter()
            .filter(|d| d.layer == Layer::MainBlend)
            .collect();
        blended.sort_by(|a, b| {
            b.center
                .distance_squared(eye)
                .total_cmp(&a.center.distance_squared(eye))
        });

        self.bind_geometry(pass);
        pass.set_bind_group(0, camera_bg, &[]);
        pass.set_pipeline(&self.blend_pipeline);
        for d in blended {
            pass.set_bind_group(1, &d.bind_group, &[]);
            pass.draw_indexed(d.first_index..d.first_index + d.index_count, d.base_vertex, 0..1);
        }
        pass.set_pipeline(&self.additive_pipeline);
        self.draw_layer(pass, Layer::MainAdditive);
        pass.set_pipeline(&self.subtract_pipeline);
        self.draw_layer(pass, Layer::MainSubtract);
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, tex: &StageTexture) -> wgpu::Texture {
    let img = &tex.image;
    let size = wgpu::Extent3d {
        width: img.width.max(1),
        height: img.height.max(1),
        depth_or_array_layers: 1,
    };
    let format = if tex.srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stage-texture"),
        size,
        mip_level_count: img.mips.len().max(1) as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    for (level, data) in img.mips.iter().enumerate() {
        let w = (img.width >> level).max(1);
        let h = (img.height >> level).max(1);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    texture
}
