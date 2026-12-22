//! GPU resources and draw submission for stages assembled from game archives.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use toki_formats::dds::RgbaImage;
use toki_formats::dxbc::wgsl::ResourceKind;
use toki_formats::emd::TextureAddress;
use toki_formats::stage::{BlendMode, StageAsset, StageDraw, StageGameMaterial, StageTexture};
use wgpu::util::DeviceExt;

use crate::camera::{SceneTargets, SceneView};
use crate::game_shader::{
    Blend, DrawMaterial, FrameConstants, GameDraw, GameShaderCache, MaterialState, SceneTextures,
    SharedCbuffers, StageTextureRole, VertexSource, stage_texture_role, upload_cube, write_mips,
};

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
    /// Only read by the game's shaders.
    tangent: [f32; 3],
}

pub(crate) const STAGE_VERTEX_SIZE: usize = std::mem::size_of::<GpuVertex>();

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

impl Layer {
    fn new(d: &StageDraw, game: Option<&StageGameMaterial>) -> Self {
        let m = &d.material;
        if m.is_floor_veil {
            return Self::FloorVeil;
        }
        if m.is_reflection {
            return match m.blend {
                BlendMode::Opaque | BlendMode::AlphaTest => Self::ReflectionOpaque,
                BlendMode::AlphaBlend => Self::ReflectionBlend,
                BlendMode::Additive => Self::ReflectionAdditive,
                BlendMode::Subtract => Self::ReflectionSubtract,
            };
        }
        // The game's shaders go by the material alone; the engine's shader
        // stands in for some of them with a blend of its own.
        if let Some(g) = game {
            return match MaterialState::from_emm(Some(&g.emm)).blend {
                Blend::Opaque => Self::MainOpaque,
                Blend::Alpha => Self::MainBlend,
                Blend::Additive => Self::MainAdditive,
                Blend::Subtract => Self::MainSubtract,
            };
        }
        match m.blend {
            BlendMode::Opaque | BlendMode::AlphaTest => Self::MainOpaque,
            BlendMode::AlphaBlend => Self::MainBlend,
            BlendMode::Additive => Self::MainAdditive,
            BlendMode::Subtract => Self::MainSubtract,
        }
    }
}

struct DrawCall {
    layer: Layer,
    /// Whether shadows are cut out by the texture's alpha.
    cutout: bool,
    /// Set when the material's own technique draws this; otherwise the
    /// engine's shader does, with `bind_group`.
    game: Option<GameDraw>,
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
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_cutout_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    draws: Vec<DrawCall>,
    shared_cbuffers: SharedCbuffers,
    _textures: Vec<wgpu::Texture>,
    _buffers: Vec<wgpu::Buffer>,
}

impl StageGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        targets: &SceneTargets,
        stage: &StageAsset,
        mut game_shaders: Option<&mut GameShaderCache>,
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
            bind_group_layouts: &[Some(targets.camera_bgl), Some(&material_bgl)],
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
                        format: targets.color_format,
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
                    format: targets.depth_format,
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

        let caster = |label, vertex, fragment| {
            targets.shadow.caster_pipeline(
                device,
                label,
                vertex,
                fragment,
                GpuVertex::layout(),
                &material_bgl,
            )
        };
        let shadow_pipeline = caster("stage-shadow", "vs_stage", None);
        let shadow_cutout_pipeline = caster("stage-shadow-cutout", "vs_cutout", Some("fs_cutout"));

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
        // The game's shaders work on the stored values.
        let raw_views: Vec<wgpu::TextureView> = textures
            .iter()
            .map(|t| {
                t.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(wgpu::TextureFormat::Rgba8Unorm),
                    ..Default::default()
                })
            })
            .collect();
        let environment = stage
            .lighting
            .environment_cube
            .as_ref()
            .map(|faces| upload_cube(device, queue, faces));
        let scene_textures = SceneTextures::new(device, queue, targets.shadow);
        let mut shared_cbuffers = SharedCbuffers::default();

        let sampler = stage_sampler(device, TextureAddress::Wrap, TextureAddress::Wrap);
        let mut samplers: HashMap<(TextureAddress, TextureAddress), wgpu::Sampler> = HashMap::new();
        for slot in stage
            .draws
            .iter()
            .filter_map(|d| d.game.as_ref())
            .flat_map(|g| &g.slots)
        {
            samplers
                .entry((slot.address_u, slot.address_v))
                .or_insert_with(|| stage_sampler(device, slot.address_u, slot.address_v));
        }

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
                tangent: v.tangent,
            }));
            indices.extend_from_slice(&d.indices);

            let m = &d.material;
            // The mirror image and the floor veil stand in for the game's
            // reflection texture, which only the engine's shader knows about.
            let game = d
                .game
                .as_ref()
                .filter(|_| !m.is_reflection && !m.is_floor_veil)
                .and_then(|g| {
                    let technique = game_shaders.as_deref_mut()?.technique(
                        device,
                        &g.emm.shader,
                        VertexSource::Stage,
                    )?;
                    let material = DrawMaterial {
                        emm: Some(g.emm.clone()),
                        tiles: g.slots.iter().map(|s| s.tile).collect(),
                    };
                    GameDraw::new(
                        device,
                        technique,
                        material,
                        &mut shared_cbuffers,
                        &scene_textures,
                        |b| match (stage_texture_role(b.name.as_deref())?, &b.kind) {
                            (StageTextureRole::EnvironmentCube, _) => environment.as_ref(),
                            // Slot 0 of glass materials holds the cubemap itself.
                            (StageTextureRole::Slot(_), ResourceKind::Texture { dim, .. })
                                if *dim == toki_formats::dxbc::wgsl::TextureDim::Cube =>
                            {
                                environment.as_ref()
                            }
                            (StageTextureRole::Slot(i), _) => {
                                Some(&raw_views[g.slots.get(i)?.texture?])
                            }
                        },
                        |b| match stage_texture_role(b.name.as_deref())? {
                            StageTextureRole::Slot(i) => {
                                let slot = g.slots.get(i)?;
                                samplers.get(&(slot.address_u, slot.address_v))
                            }
                            StageTextureRole::EnvironmentCube => None,
                        },
                    )
                });
            let layer = Layer::new(d, d.game.as_ref().filter(|_| game.is_some()));

            let mut flags = 0;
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
                scroll: [m.uv_scroll[0], m.uv_scroll[1], m.opacity, 0.0],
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
                cutout: m.blend == BlendMode::AlphaTest,
                game,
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
            "Uploaded stage {}: {} draws ({} with the game's shaders), {} vertices, {} triangles, {} textures",
            stage.code,
            draws.len(),
            draws.iter().filter(|d| d.game.is_some()).count(),
            vertices.len(),
            indices.len() / 3,
            stage.textures.len()
        );

        Self {
            opaque_pipeline,
            blend_pipeline,
            additive_pipeline,
            subtract_pipeline,
            shadow_pipeline,
            shadow_cutout_pipeline,
            vertex_buffer,
            index_buffer,
            draws,
            shared_cbuffers,
            _textures: textures,
            _buffers: buffers,
        }
    }

    /// How many draws use the game's own shaders.
    pub fn game_shader_draws(&self) -> usize {
        self.draws.iter().filter(|d| d.game.is_some()).count()
    }

    /// Fills the constant buffers of the draws that use the game's shaders.
    pub fn update_game_constants(&mut self, queue: &wgpu::Queue, view: &SceneView) {
        let frame = FrameConstants {
            view: view.view,
            projection: view.projection,
            model: Mat4::IDENTITY,
            eye: view.eye,
            shadow: &view.shadow,
            lighting: view.lighting,
            light: view.lighting.stage_light,
            hemisphere: view.lighting.stage_hemisphere,
            time: view.time,
            screen: view.screen,
            skin: &[],
            overrides: view.overrides,
        };
        self.shared_cbuffers.update(queue, &frame);
        for g in self.draws.iter_mut().filter_map(|d| d.game.as_mut()) {
            g.update(queue, &frame);
        }
    }

    fn bind_geometry(&self, pass: &mut wgpu::RenderPass) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// The engine's pipeline for a layer.
    fn engine_pipeline(&self, layer: Layer) -> &wgpu::RenderPipeline {
        match layer {
            Layer::ReflectionOpaque | Layer::MainOpaque => &self.opaque_pipeline,
            Layer::ReflectionBlend | Layer::FloorVeil | Layer::MainBlend => &self.blend_pipeline,
            Layer::ReflectionAdditive | Layer::MainAdditive => &self.additive_pipeline,
            Layer::ReflectionSubtract | Layer::MainSubtract => &self.subtract_pipeline,
        }
    }

    fn draw_one(&self, pass: &mut wgpu::RenderPass, camera_bg: &wgpu::BindGroup, d: &DrawCall) {
        if let Some(g) = &d.game {
            pass.set_pipeline(&g.pipeline);
            pass.set_bind_group(0, &g.bind_group, &[]);
        } else {
            pass.set_pipeline(self.engine_pipeline(d.layer));
            pass.set_bind_group(0, camera_bg, &[]);
            pass.set_bind_group(1, &d.bind_group, &[]);
        }
        pass.draw_indexed(
            d.first_index..d.first_index + d.index_count,
            d.base_vertex,
            0..1,
        );
    }

    fn draw_layer(&self, pass: &mut wgpu::RenderPass, camera_bg: &wgpu::BindGroup, layer: Layer) {
        for d in self.draws.iter().filter(|d| d.layer == layer) {
            self.draw_one(pass, camera_bg, d);
        }
    }

    /// Draws a layer from the farthest draw to the nearest.
    fn draw_sorted(
        &self,
        pass: &mut wgpu::RenderPass,
        camera_bg: &wgpu::BindGroup,
        layer: Layer,
        eye: Vec3,
    ) {
        let mut draws: Vec<&DrawCall> = self.draws.iter().filter(|d| d.layer == layer).collect();
        draws.sort_by(|a, b| {
            b.center
                .distance_squared(eye)
                .total_cmp(&a.center.distance_squared(eye))
        });
        for d in draws {
            self.draw_one(pass, camera_bg, d);
        }
    }

    /// Draws the solid stage geometry into the shadow map. The game draws every
    /// visible object; blended materials are left out here, as they mostly
    /// are light shafts and painted-on shadows.
    pub fn draw_shadow(&self, pass: &mut wgpu::RenderPass) {
        self.bind_geometry(pass);
        for (cutout, pipeline) in [
            (false, &self.shadow_pipeline),
            (true, &self.shadow_cutout_pipeline),
        ] {
            pass.set_pipeline(pipeline);
            for d in &self.draws {
                if d.layer == Layer::MainOpaque && d.cutout == cutout {
                    pass.set_bind_group(1, &d.bind_group, &[]);
                    pass.draw_indexed(
                        d.first_index..d.first_index + d.index_count,
                        d.base_vertex,
                        0..1,
                    );
                }
            }
        }
    }

    /// Draws the mirrored reflection layer, misty floor veil, and main opaque geometry.
    pub fn draw_opaque(&self, pass: &mut wgpu::RenderPass, camera_bg: &wgpu::BindGroup, eye: Vec3) {
        self.bind_geometry(pass);

        // 1. Planar reflection below y = -0.02.
        self.draw_layer(pass, camera_bg, Layer::ReflectionOpaque);
        self.draw_sorted(pass, camera_bg, Layer::ReflectionBlend, eye);
        self.draw_layer(pass, camera_bg, Layer::ReflectionAdditive);
        self.draw_layer(pass, camera_bg, Layer::ReflectionSubtract);

        // 2. Translucent mist veil at y = -0.02 softening the mirror reflection.
        self.draw_layer(pass, camera_bg, Layer::FloorVeil);

        // 3. Above-ground solid stage geometry.
        self.draw_layer(pass, camera_bg, Layer::MainOpaque);
    }

    /// Draws above-ground blended geometry back-to-front, then additive geometry.
    pub fn draw_transparent(
        &self,
        pass: &mut wgpu::RenderPass,
        camera_bg: &wgpu::BindGroup,
        eye: Vec3,
    ) {
        self.bind_geometry(pass);
        self.draw_sorted(pass, camera_bg, Layer::MainBlend, eye);
        self.draw_layer(pass, camera_bg, Layer::MainAdditive);
        self.draw_layer(pass, camera_bg, Layer::MainSubtract);
    }
}

fn stage_sampler(device: &wgpu::Device, u: TextureAddress, v: TextureAddress) -> wgpu::Sampler {
    let mode = |a| match a {
        TextureAddress::Wrap => wgpu::AddressMode::Repeat,
        TextureAddress::Mirror => wgpu::AddressMode::MirrorRepeat,
        TextureAddress::Clamp => wgpu::AddressMode::ClampToEdge,
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("stage-sampler"),
        address_mode_u: mode(u),
        address_mode_v: mode(v),
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    })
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
        view_formats: if tex.srgb {
            &[wgpu::TextureFormat::Rgba8Unorm]
        } else {
            &[]
        },
        texture_binding_view_dimension: None,
    });
    write_mips(queue, &texture, 0, img);
    texture
}
