//! GPU resources and draw submission for stages assembled from game archives.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use toki_formats::dxbc::wgsl::ResourceKind;
use toki_formats::emd::TextureAddress;
use toki_formats::stage::{BlendMode, StageAsset, StageDraw, StageGameMaterial, StageRole};
use wgpu::util::DeviceExt;

use crate::camera::{SceneTargets, SceneView, box_in_view};
use crate::game_shader::{
    Blend, DrawMaterial, FrameConstants, GameDraw, GameShaderCache, GlareTarget, MaterialState,
    SceneTextures, SharedCbuffers, StageTextureRole, VertexSource, stage_texture_role,
};
use crate::reflection::{self, ReflectionMap};
use crate::stage_particles::StageParticles;
use crate::texture;

const FLAG_ALPHA_TEST: u32 = 2;
const FLAG_VERTEX_COLOR: u32 = 4;
const FLAG_LIGHTMAP: u32 = 8;
const FLAG_ADDITIVE: u32 = 16;
const FLAG_OPAQUE: u32 = 32;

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
    MainOpaque,
    /// Solid `WATER*` objects, after the scene depth is captured.
    WaterOpaque,
    /// The other `WATER*` objects, before other blended draws.
    Water,
    MainBlend,
    MainAdditive,
    MainSubtract,
}

impl Layer {
    fn new(d: &StageDraw, game: Option<&StageGameMaterial>) -> Self {
        match Self::of_blend(d, game) {
            layer if d.material.role != StageRole::Water => layer,
            Self::MainOpaque => Self::WaterOpaque,
            _ => Self::Water,
        }
    }

    fn of_blend(d: &StageDraw, game: Option<&StageGameMaterial>) -> Self {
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
        match d.material.blend {
            BlendMode::Opaque | BlendMode::AlphaTest => Self::MainOpaque,
            BlendMode::AlphaBlend => Self::MainBlend,
            BlendMode::Additive => Self::MainAdditive,
            BlendMode::Subtract => Self::MainSubtract,
        }
    }
}

/// The draws of the stage's loose rocks, each with the index of its rock.
fn rock_draws(stage: &StageAsset) -> impl Iterator<Item = (usize, &StageDraw)> {
    (stage.rocks.iter().enumerate()).flat_map(|(i, rock)| rock.draws.iter().map(move |d| (i, d)))
}

/// What of the game's shaders a stage is drawn with.
pub(crate) fn shader_draws(
    stage: &StageAsset,
) -> impl Iterator<Item = (&str, VertexSource, MaterialState)> {
    (stage.draws.iter().chain(rock_draws(stage).map(|(_, d)| d))).filter_map(|d| {
        let emm = &d.game.as_ref()?.emm;
        let state = MaterialState {
            mirrored: d.material.role == StageRole::Reflected,
            ..MaterialState::on(VertexSource::Stage, Some(emm))
        };
        Some((emm.shader.as_str(), VertexSource::Stage, state))
    })
}

/// The loose rocks of a stage ([`crate::rocks`]). All copies of a rock are one draw, whose
/// geometry is made anew for each frame.
struct RockDraws {
    /// One for each of `sources`.
    draws: Vec<DrawCall>,
    sources: Vec<RockSource>,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
}

/// A part of a rock's model.
struct RockSource {
    /// In [`StageAsset::rocks`].
    rock: usize,
    vertices: Vec<GpuVertex>,
    indices: Vec<u32>,
}

impl RockDraws {
    /// Puts copies of the rocks at `places`, each with its index in [`StageAsset::rocks`].
    fn place(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, places: &[(usize, Mat4)]) {
        let mut vertices: Vec<GpuVertex> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        for (source, draw) in self.sources.iter().zip(&mut self.draws) {
            (draw.first_index, draw.base_vertex) = (indices.len() as u32, vertices.len() as i32);
            let (mut low, mut high) = (Vec3::MAX, Vec3::MIN);
            let copies = places.iter().filter(|(rock, _)| *rock == source.rock);
            for (copy, (_, place)) in copies.enumerate() {
                let first = (copy * source.vertices.len()) as u32;
                indices.extend(source.indices.iter().map(|i| first + i));
                vertices.extend(source.vertices.iter().map(|v| {
                    let turn = |n: [f32; 3]| place.transform_vector3(n.into()).into();
                    let position = place.transform_point3(v.position.into());
                    (low, high) = (low.min(position), high.max(position));
                    GpuVertex {
                        position: position.into(),
                        normal: turn(v.normal),
                        tangent: turn(v.tangent),
                        ..*v
                    }
                }));
            }
            draw.index_count = indices.len() as u32 - draw.first_index;
            draw.bounds = (low, high);
            draw.center = (low + high) * 0.5;
        }
        let (vertices, indices) = (
            bytemuck::cast_slice(&vertices),
            bytemuck::cast_slice(&indices),
        );
        for (buffer, bytes, usage) in [
            (
                &mut self.vertex_buffer,
                vertices,
                wgpu::BufferUsages::VERTEX,
            ),
            (&mut self.index_buffer, indices, wgpu::BufferUsages::INDEX),
        ] {
            if buffer.size() < bytes.len() as u64 {
                *buffer = rock_buffer(device, usage, bytes.len().next_power_of_two());
            }
            queue.write_buffer(buffer, 0, bytes);
        }
    }

    fn is_empty(&self) -> bool {
        self.draws.iter().all(|d| d.index_count == 0)
    }
}

fn rock_buffer(device: &wgpu::Device, usage: wgpu::BufferUsages, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stage-rocks"),
        size: size as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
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
    bounds: (Vec3, Vec3),
    /// Whether any of it can be on screen this frame.
    visible: bool,
    /// The same for the shadow map.
    casts_shadow: bool,
    reads_scene_depth: bool,
    reads_reflection: bool,
}

/// Uploaded stage ready for rendering.
pub struct StageGpu {
    opaque_pipeline: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    additive_pipeline: wgpu::RenderPipeline,
    subtract_pipeline: wgpu::RenderPipeline,
    reflected_opaque_pipeline: wgpu::RenderPipeline,
    reflected_blend_pipeline: wgpu::RenderPipeline,
    reflected_additive_pipeline: wgpu::RenderPipeline,
    reflected_subtract_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_cutout_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    draws: Vec<DrawCall>,
    /// `REF*` objects, drawn only into the floor reflection.
    reflected: Vec<DrawCall>,
    rocks: RockDraws,
    has_water: bool,
    /// Snow, embers, confetti or grass.
    particles: Option<StageParticles>,
    /// Skips draws that are out of view. Only off to measure what it saves.
    pub cull: bool,
    shared_cbuffers: SharedCbuffers,
    reflected_cbuffers: SharedCbuffers,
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

        let make_pipeline =
            |label: &str, blend: Option<wgpu::BlendState>, depth_write: bool, mrt: bool| {
                let target = wgpu::ColorTargetState {
                    format: targets.color_format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                };
                let targets_single = [Some(target.clone())];
                let targets_mrt = [Some(target.clone()), Some(target)];
                let color_targets: &[Option<wgpu::ColorTargetState>] =
                    if mrt { &targets_mrt } else { &targets_single };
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
                        targets: color_targets,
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

        let additive_blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        });
        // Eva BLEND_SUB: dst - src * src_alpha (the shader premultiplies by alpha).
        let subtract_blend = Some(wgpu::BlendState {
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
        });
        let opaque_pipeline = make_pipeline("stage-opaque", None, true, true);
        let blend_pipeline = make_pipeline(
            "stage-blend",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            true,
        );
        let additive_pipeline = make_pipeline("stage-additive", additive_blend, false, true);
        let subtract_pipeline = make_pipeline("stage-subtract", subtract_blend, false, true);

        let reflected_opaque_pipeline = make_pipeline("stage-ref-opaque", None, true, false);
        let reflected_blend_pipeline = make_pipeline(
            "stage-ref-blend",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            false,
        );
        let reflected_additive_pipeline =
            make_pipeline("stage-ref-additive", additive_blend, false, false);
        let reflected_subtract_pipeline =
            make_pipeline("stage-ref-subtract", subtract_blend, false, false);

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
            .map(|t| texture::upload(device, queue, "stage-texture", &t.image, t.srgb))
            .collect();
        let white = texture::plain([255; 4]);
        let white = texture::upload(device, queue, "stage-texture", &white, true);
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
                    format: Some(t.format().remove_srgb_suffix()),
                    ..Default::default()
                })
            })
            .collect();
        let environment = stage
            .lighting
            .environment_cube
            .as_ref()
            .map(|faces| texture::upload_cube(device, queue, faces));
        let scene_textures = SceneTextures::new(device, queue, targets.shadow);
        let mut shared_cbuffers = SharedCbuffers::default();
        let mut reflected_cbuffers = SharedCbuffers::default();

        let sampler = stage_sampler(device, TextureAddress::Wrap, TextureAddress::Wrap);
        let mut samplers: HashMap<(TextureAddress, TextureAddress), wgpu::Sampler> = HashMap::new();
        let all_draws = || (stage.draws.iter()).chain(rock_draws(stage).map(|(_, d)| d));
        for slot in all_draws()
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
        let mut reflected = Vec::new();
        let mut buffers = Vec::with_capacity(stage.draws.len());

        let mut rock_calls = Vec::new();
        let mut rock_sources = Vec::new();

        let rocks = rock_draws(stage).map(|(rock, d)| (Some(rock), d));
        for (rock, d) in (stage.draws.iter().map(|d| (None, d))).chain(rocks) {
            let base_vertex = vertices.len() as i32;
            let first_index = indices.len() as u32;
            let own_vertices = d.vertices.iter().map(|v| GpuVertex {
                position: v.position,
                normal: v.normal,
                uv: v.uv,
                uv2: v.uv2,
                color: v.color,
                tangent: v.tangent,
            });
            if let Some(rock) = rock {
                rock_sources.push(RockSource {
                    rock,
                    vertices: own_vertices.collect(),
                    indices: d.indices.clone(),
                });
            } else {
                vertices.extend(own_vertices);
                indices.extend_from_slice(&d.indices);
            }

            let mut reads_scene_depth = false;
            let mut reads_reflection = false;
            let m = &d.material;
            let mirrored = m.role == StageRole::Reflected;
            let game = d.game.as_ref().and_then(|g| {
                let technique = game_shaders.as_deref_mut()?.technique(
                    device,
                    &g.emm.shader,
                    VertexSource::Stage,
                )?;
                let material = DrawMaterial {
                    emm: Some(g.emm.clone()),
                    tiles: g.slots.iter().map(|s| s.tile).collect(),
                    mirrored,
                    fighter: false,
                    tint: None,
                    anim: Default::default(),
                    battle_damage: None,
                };
                GameDraw::new(
                    device,
                    technique,
                    material,
                    if mirrored {
                        &mut reflected_cbuffers
                    } else {
                        &mut shared_cbuffers
                    },
                    &scene_textures,
                    |b| match (stage_texture_role(b.name.as_deref())?, &b.kind) {
                        (StageTextureRole::EnvironmentCube, _) => environment.as_ref(),
                        // The image cannot be read while it is drawn.
                        (StageTextureRole::Reflection, _) => {
                            reads_reflection = true;
                            (!mirrored).then_some(&targets.reflection.view)
                        }
                        (StageTextureRole::SceneDepth, _) => {
                            reads_scene_depth = true;
                            Some(&targets.depth.view)
                        }
                        (StageTextureRole::Refraction, _) => Some(&scene_textures.empty),
                        (StageTextureRole::WaterNoise, _) => targets.water_noise.map(|n| &n.view),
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
                        StageTextureRole::EnvironmentCube
                        | StageTextureRole::SceneDepth
                        | StageTextureRole::Refraction => None,
                        StageTextureRole::Reflection => Some(&targets.reflection.sampler),
                        StageTextureRole::WaterNoise => targets.water_noise.map(|n| &n.sampler),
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

            let list = match rock {
                Some(_) => &mut rock_calls,
                None if mirrored => &mut reflected,
                None => &mut draws,
            };
            let bounds = (Vec3::from(d.bounds_min), Vec3::from(d.bounds_max));
            list.push(DrawCall {
                layer,
                cutout: m.blend == BlendMode::AlphaTest,
                game,
                bind_group,
                first_index,
                index_count: match rock {
                    // Until there are copies of it.
                    Some(_) => 0,
                    None => d.indices.len() as u32,
                },
                base_vertex,
                center: (bounds.0 + bounds.1) * 0.5,
                bounds,
                visible: true,
                casts_shadow: true,
                reads_scene_depth,
                reads_reflection,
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
            draws.len() + reflected.len(),
            draws
                .iter()
                .chain(&reflected)
                .filter(|d| d.game.is_some())
                .count(),
            vertices.len(),
            indices.len() / 3,
            stage.textures.len()
        );

        Self {
            opaque_pipeline,
            blend_pipeline,
            additive_pipeline,
            subtract_pipeline,
            reflected_opaque_pipeline,
            reflected_blend_pipeline,
            reflected_additive_pipeline,
            reflected_subtract_pipeline,
            shadow_pipeline,
            shadow_cutout_pipeline,
            vertex_buffer,
            index_buffer,
            draws,
            reflected,
            rocks: RockDraws {
                draws: rock_calls,
                sources: rock_sources,
                vertex_buffer: rock_buffer(device, wgpu::BufferUsages::VERTEX, 4),
                index_buffer: rock_buffer(device, wgpu::BufferUsages::INDEX, 4),
            },
            cull: true,
            has_water: stage
                .draws
                .iter()
                .any(|d| d.material.role == StageRole::Water),
            particles: stage
                .particles
                .as_ref()
                // The game has drifting grass only with its enhanced graphics
                // (`MassiveParticlesInterface::IsPresetDisableOption`).
                .filter(|p| targets.water_noise.is_some() || p.def.preset != "GrassFlow")
                .and_then(|p| StageParticles::new(device, queue, targets, p)),
            shared_cbuffers,
            reflected_cbuffers,
            _textures: textures,
            _buffers: buffers,
        }
    }

    /// How many draws use the game's own shaders.
    pub fn game_shader_draws(&self) -> usize {
        self.draws
            .iter()
            .chain(&self.reflected)
            .filter(|d| d.game.is_some())
            .count()
    }

    /// Gets the stage ready to draw `view`: finds the draws it can show, and
    /// fills the constant buffers of those that use the game's shaders.
    pub fn update_game_constants(&mut self, queue: &wgpu::Queue, view: &SceneView) {
        fill_constants(
            queue,
            view,
            &mut self.shared_cbuffers,
            &mut self.draws,
            self.cull,
            GlareTarget::Stage,
        );
        if !self.rocks.is_empty() {
            let (shared, draws) = (&mut self.shared_cbuffers, &mut self.rocks.draws);
            // Those without a copy have bounds that nothing can see.
            fill_constants(queue, view, shared, draws, true, GlareTarget::Stage);
        }
        if self.needs_reflection() {
            let lighting = reflection::lighting(view.lighting);
            fill_constants(
                queue,
                &reflection::mirrored(view, &lighting),
                &mut self.reflected_cbuffers,
                &mut self.reflected,
                self.cull,
                GlareTarget::None,
            );
        }
    }

    /// Puts the stage's loose rocks at `places`, each with its index in [`StageAsset::rocks`].
    /// Before [`Self::update_game_constants`].
    pub fn place_rocks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        places: &[(usize, Mat4)],
    ) {
        if !(places.is_empty() && self.rocks.is_empty()) {
            self.rocks.place(device, queue, places);
        }
    }

    /// How many draws are in view, and how many there are, without shadows
    /// and reflections.
    pub fn draws_in_view(&self) -> (usize, usize) {
        let visible = self.draws.iter().filter(|d| d.visible).count();
        (visible, self.draws.len())
    }

    /// Whether what is in view reads the scene depth, which then has to be
    /// captured before [`Self::draw_water`].
    pub fn needs_scene_depth(&self) -> bool {
        self.draws.iter().any(|d| d.visible && d.reads_scene_depth)
    }

    /// Whether water or a mirror floor is in view, which needs the reflection
    /// image. As in the game, only stages with `WATER*` objects have one.
    pub fn needs_reflection(&self) -> bool {
        self.has_water && self.draws.iter().any(|d| d.visible && d.reads_reflection)
    }

    /// Draws the floor reflection into its image, if anything in view shows it.
    /// [`crate::screen_reflection`] adds the rest of the scenery to it.
    pub fn draw_reflection(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        map: &ReflectionMap,
        scene: &SceneView,
    ) {
        if !self.needs_reflection() {
            return;
        }
        let lighting = reflection::lighting(scene.lighting);
        let scene = reflection::mirrored(scene, &lighting);
        let mut pass = map.begin(queue, encoder, &scene);
        self.bind_geometry(&mut pass);
        let camera = &map.camera_bind_group;
        let list = &self.reflected;
        self.draw_layer(&mut pass, camera, list, Layer::MainOpaque, false);
        self.draw_sorted(&mut pass, camera, list, Layer::MainBlend, scene.eye, false);
        self.draw_layer(&mut pass, camera, list, Layer::MainAdditive, false);
        self.draw_layer(&mut pass, camera, list, Layer::MainSubtract, false);
    }

    fn bind_rocks(&self, pass: &mut wgpu::RenderPass) {
        pass.set_vertex_buffer(0, self.rocks.vertex_buffer.slice(..));
        pass.set_index_buffer(self.rocks.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    }

    fn bind_geometry(&self, pass: &mut wgpu::RenderPass) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// The engine's pipeline for a layer.
    fn engine_pipeline(&self, layer: Layer, mrt: bool) -> &wgpu::RenderPipeline {
        if mrt {
            match layer {
                Layer::MainOpaque | Layer::WaterOpaque => &self.opaque_pipeline,
                Layer::Water | Layer::MainBlend => &self.blend_pipeline,
                Layer::MainAdditive => &self.additive_pipeline,
                Layer::MainSubtract => &self.subtract_pipeline,
            }
        } else {
            match layer {
                Layer::MainOpaque | Layer::WaterOpaque => &self.reflected_opaque_pipeline,
                Layer::Water | Layer::MainBlend => &self.reflected_blend_pipeline,
                Layer::MainAdditive => &self.reflected_additive_pipeline,
                Layer::MainSubtract => &self.reflected_subtract_pipeline,
            }
        }
    }

    fn draw_one(
        &self,
        pass: &mut wgpu::RenderPass,
        camera_bg: &wgpu::BindGroup,
        d: &DrawCall,
        mrt: bool,
    ) {
        if let Some(g) = &d.game {
            pass.set_pipeline(&g.pipeline);
            pass.set_bind_group(0, &g.bind_group, &[]);
        } else {
            pass.set_pipeline(self.engine_pipeline(d.layer, mrt));
            pass.set_bind_group(0, camera_bg, &[]);
            pass.set_bind_group(1, &d.bind_group, &[]);
        }
        pass.draw_indexed(
            d.first_index..d.first_index + d.index_count,
            d.base_vertex,
            0..1,
        );
    }

    fn draw_layer(
        &self,
        pass: &mut wgpu::RenderPass,
        camera_bg: &wgpu::BindGroup,
        draws: &[DrawCall],
        layer: Layer,
        mrt: bool,
    ) {
        for d in draws.iter().filter(|d| d.visible && d.layer == layer) {
            self.draw_one(pass, camera_bg, d, mrt);
        }
    }

    /// Draws a layer from the farthest draw to the nearest.
    fn draw_sorted(
        &self,
        pass: &mut wgpu::RenderPass,
        camera_bg: &wgpu::BindGroup,
        draws: &[DrawCall],
        layer: Layer,
        eye: Vec3,
        mrt: bool,
    ) {
        let mut draws: Vec<&DrawCall> = draws
            .iter()
            .filter(|d| d.visible && d.layer == layer)
            .collect();
        draws.sort_by(|a, b| {
            b.center
                .distance_squared(eye)
                .total_cmp(&a.center.distance_squared(eye))
        });
        for d in draws {
            self.draw_one(pass, camera_bg, d, mrt);
        }
    }

    /// Draws the solid stage geometry into the shadow map. The game draws every
    /// visible object; blended materials are left out here, as they mostly
    /// are light shafts and painted-on shadows.
    pub fn draw_shadow(&self, pass: &mut wgpu::RenderPass) {
        self.bind_geometry(pass);
        self.draw_shadows_of(pass, &self.draws);
        if !self.rocks.is_empty() {
            self.bind_rocks(pass);
            self.draw_shadows_of(pass, &self.rocks.draws);
        }
    }

    fn draw_shadows_of(&self, pass: &mut wgpu::RenderPass, draws: &[DrawCall]) {
        for (cutout, pipeline) in [
            (false, &self.shadow_pipeline),
            (true, &self.shadow_cutout_pipeline),
        ] {
            pass.set_pipeline(pipeline);
            for d in draws {
                if d.casts_shadow && d.layer == Layer::MainOpaque && d.cutout == cutout {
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

    /// Draws the solid stage geometry.
    pub fn draw_opaque(&self, pass: &mut wgpu::RenderPass, camera_bg: &wgpu::BindGroup) {
        self.bind_geometry(pass);
        self.draw_layer(pass, camera_bg, &self.draws, Layer::MainOpaque, true);
        if !self.rocks.is_empty() {
            self.bind_rocks(pass);
            self.draw_layer(pass, camera_bg, &self.rocks.draws, Layer::MainOpaque, true);
        }
    }

    /// Draws water.
    pub fn draw_water(&self, pass: &mut wgpu::RenderPass, camera_bg: &wgpu::BindGroup, eye: Vec3) {
        self.bind_geometry(pass);
        self.draw_layer(pass, camera_bg, &self.draws, Layer::WaterOpaque, true);
        self.draw_sorted(pass, camera_bg, &self.draws, Layer::Water, eye, true);
    }

    /// Draws blended geometry back-to-front, then additive geometry.
    pub fn draw_transparent(
        &self,
        pass: &mut wgpu::RenderPass,
        camera_bg: &wgpu::BindGroup,
        eye: Vec3,
    ) {
        self.bind_geometry(pass);
        self.draw_sorted(pass, camera_bg, &self.draws, Layer::MainBlend, eye, true);
        self.draw_layer(pass, camera_bg, &self.draws, Layer::MainAdditive, true);
        self.draw_layer(pass, camera_bg, &self.draws, Layer::MainSubtract, true);
    }

    /// Reads this shadow map from now on.
    pub(crate) fn bind_shadow(&mut self, device: &wgpu::Device, map: &wgpu::TextureView) {
        let all = [&mut self.draws, &mut self.reflected, &mut self.rocks.draws];
        for draw in all.into_iter().flatten() {
            if let Some(game) = &mut draw.game {
                game.bind_shadow(device, map);
            }
        }
    }

    /// Moves the stage's particles on to `tick` of the battle.
    pub fn update_particles(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &SceneView,
        tick: u64,
    ) {
        if let Some(particles) = &mut self.particles {
            particles.update(queue, encoder, view, tick);
        }
    }

    /// Draws the stage's particles. The game does so after everything else of
    /// the stage and before the effects.
    pub fn draw_particles(&self, pass: &mut wgpu::RenderPass) {
        if let Some(particles) = &self.particles {
            particles.draw(pass);
        }
    }
}

/// Marks the draws `view` can show and fills their constants. The others keep
/// what they had until they come into view.
fn fill_constants(
    queue: &wgpu::Queue,
    view: &SceneView,
    shared: &mut SharedCbuffers,
    draws: &mut [DrawCall],
    cull: bool,
    glare_target: GlareTarget,
) {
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
        elapsed_time: 0.0,
        object_color: Vec4::ONE,
        fade: Default::default(),
        sub_buffer: Default::default(),
        dyn_toon: Default::default(),
        glare_target,
        screen: view.screen,
        skin: &[],
        overrides: view.overrides,
    };
    shared.update(queue, &frame);
    let view_proj = view.projection * view.view;
    for d in draws {
        d.visible = !cull || box_in_view(view_proj, d.bounds.0, d.bounds.1);
        d.casts_shadow = !cull || box_in_view(view.shadow.view_proj, d.bounds.0, d.bounds.1);
        if let Some(g) = d.game.as_mut().filter(|_| d.visible) {
            g.update(queue, &frame);
        }
    }
}

pub(crate) fn address_mode(address: TextureAddress) -> wgpu::AddressMode {
    match address {
        TextureAddress::Wrap => wgpu::AddressMode::Repeat,
        TextureAddress::Mirror => wgpu::AddressMode::MirrorRepeat,
        TextureAddress::Clamp => wgpu::AddressMode::ClampToEdge,
    }
}

fn stage_sampler(device: &wgpu::Device, u: TextureAddress, v: TextureAddress) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("stage-sampler"),
        address_mode_u: address_mode(u),
        address_mode_v: address_mode(v),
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
