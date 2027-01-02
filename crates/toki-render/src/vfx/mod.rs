//! Dragon Ball Xenoverse 2 VFX runtime & game-shader WebGPU renderer.
//!
//! Translates `xgcore/Eva` (`EmParticle`, `EmTrace`, `EmObject`, `EmMotion`,
//! `IEmColorFadeEngine`) and `DBXV2/Game/Vfx` (`Manager`, `ResourceContainer`,
//! `Effect`, `Particle`, `Trace`, `Object`, `ColorFade`) into a rollback-safe
//! presentation subsystem that runs strictly outside `BattleWorld` and draws
//! with the game's actual DXBC→WGSL shaders via [`GameShaderCache`].

pub mod battle;
pub mod color_fade;
pub mod effect;
pub mod light;
pub mod loader;
pub mod object;
pub mod particle;
mod ribbon;
pub mod trace;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use toki_formats::dds::DdsImage;
use toki_formats::ecf::EcfFile;
use toki_formats::eepk::{EepkFile, PoolKind, flags20, flags24};
use toki_formats::ema::EmaFile;
use toki_formats::emb::{Emm, EmmMaterial};
use toki_formats::emd::TextureAddress;
use toki_formats::emo::EmoFile;
use toki_formats::emp::EmpFile;
use toki_formats::etr::EtrFile;
use wgpu::util::DeviceExt;

use crate::camera::{SceneTargets, SceneView, box_in_view};
use crate::game_shader::{
    Blend, CarveStep, DrawMaterial, FadeColors, FrameConstants, GameDraw, GameShaderCache,
    GlareTarget, MaterialAnimOverrides, MaterialState, SceneTextures, SharedCbuffers, VertexSource,
};
use crate::low_rez::SubScene;
use crate::scene_depth::{SceneColor, SceneDepth};
use crate::stage::address_mode;
use crate::texture;
use crate::vfx::color_fade::{ColorFadeInstance, OwnerColorFades};
use crate::vfx::effect::{EffectTransform, VfxCamera, VfxOwnerState, VfxRng};
use crate::vfx::light::{ActiveVfxLight, LightInstance};
use crate::vfx::object::{EmoResource, ObjectInstance};
use crate::vfx::particle::ParticleInstance;
use crate::vfx::trace::TraceInstance;

/// Unified VFX vertex layout matching [`VertexSource::Vfx`] (`68` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct VfxVertex {
    pub position: [f32; 3], // 0  POSITION0
    pub normal: [f32; 3],   // 12 NORMAL0
    pub tangent: [f32; 3],  // 24 TANGENT0
    pub uv0: [f32; 2],      // 36 TEXCOORD0
    pub uv1: [f32; 2],      // 44 TEXCOORD1
    pub color: [f32; 4],    // 52 COLOR0
}

const _: () = assert!(std::mem::size_of::<VfxVertex>() == crate::game_shader::VFX_VERTEX_SIZE);

/// CPU-parsed `#EMO` object element inside a [`VfxPackageAsset`].
#[derive(Debug, Clone)]
pub struct VfxObjectAsset {
    pub emo: Arc<EmoFile>,
    pub emm: Option<Emm>,
    pub textures: Vec<DdsImage>,
    pub obj_motion: Option<Arc<EmaFile>>,
    pub mat_motion: Option<Arc<EmaFile>>,
}

/// Complete CPU-parsed `.eepk` package ready to upload to the GPU (works identically
/// on native and WASM, with zero extracted files on disk).
#[derive(Debug, Clone)]
pub struct VfxPackageAsset {
    /// `(bank, id)` routing key (e.g. `(0, 0)` = `BTL_CMN`, `(0, 1)` = `BTL_AURA`,
    /// `(1, stage_id)` = stage `BG_*.eepk`, `(2, chara_id)` = character `.eepk`).
    pub key: (i16, i32),
    pub name: String,
    pub eepk: EepkFile,
    pub particles: Vec<Option<Arc<EmpFile>>>,
    pub particle_emm: Option<Emm>,
    pub particle_textures: Vec<DdsImage>,
    pub traces: Vec<Option<Arc<EtrFile>>>,
    pub trace_emm: Option<Emm>,
    pub trace_textures: Vec<DdsImage>,
    pub objects: Vec<Option<VfxObjectAsset>>,
    pub color_fades: Vec<Option<Arc<EcfFile>>>,
    pub lights: Vec<Option<Arc<EmaFile>>>,
}

/// Spawn parameters (`MobVfxParam` / `Vfx::Manager::Play`).
#[derive(Debug, Clone, Default)]
pub struct PlayVfxParams {
    pub bank: i16,
    pub package_id: i32,
    pub effect_id: u32,
    pub owner_id: Option<u32>,
    pub place: Vec3,
    pub direction: Vec3,
    pub extra_euler: Vec3,
    pub ground_height: f32,
    /// What the effect is at, for the effects that differ by kind of ground
    /// ([`toki_formats::eepk::EepkEffect::by_ground`]).
    pub ground: Option<EffectGround>,
    /// Ends the same effect in half a second if one is within two metres (`m_value58` & 4).
    pub replace_near: bool,
    /// The size that whoever plays the effect gives it (`MobVfxParam +0x40`), if not 1. It goes
    /// into the matrix, so particles start farther apart but are not larger.
    pub scale: Option<f32>,
}

/// The surface of the stage that an effect finds (`Vfx::ManagerEntry::Dispatch`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectGround {
    /// Of ground or water; walls and objects have none.
    pub height: Option<f32>,
    /// What is added to the number of the effect.
    pub kind: u32,
}

/// The bank of the stage's own effects.
const STAGE_BANK: i16 = 1;

/// The height of the ground where there is none.
const NO_GROUND: f32 = -10000.0;

/// How many craters show at once (`Common::DecalManager`).
const MAX_CRATERS: usize = 32;

/// How long a replaced effect still shows (`Particle::m_fade_timer`, 0.5 s).
const REPLACE_FRAMES: f32 = 30.0;

struct ObjectGpuResources {
    resource: Arc<EmoResource>,
    emm: Option<Emm>,
    _textures: Vec<wgpu::Texture>,
    views: Vec<wgpu::TextureView>,
}

struct PackageGpu {
    eepk: EepkFile,
    particles: Vec<Option<Arc<EmpFile>>>,
    particle_emm: Option<Emm>,
    _particle_textures: Vec<wgpu::Texture>,
    particle_views: Vec<wgpu::TextureView>,
    traces: Vec<Option<Arc<EtrFile>>>,
    trace_emm: Option<Emm>,
    _trace_textures: Vec<wgpu::Texture>,
    trace_views: Vec<wgpu::TextureView>,
    objects: Vec<Option<ObjectGpuResources>>,
    color_fades: Vec<Option<Arc<EcfFile>>>,
    lights: Vec<Option<Arc<EmaFile>>>,
}

impl PackageGpu {
    /// The materials of all particles, traces and objects, and whether they are on craters.
    fn materials(&self) -> impl Iterator<Item = (&EmmMaterial, bool)> {
        let spawns = self.eepk.effects.iter().flatten().flat_map(|e| &e.spawns);
        let craters: HashSet<usize> = spawns
            .filter(|s| s.pool_kind() == Some(PoolKind::Object) && s.flags24 & flags24::CARVE != 0)
            .map(|s| usize::from(s.resource_index))
            .collect();
        let objects = self.objects.iter().enumerate();
        let lists = objects.filter_map(move |(i, o)| {
            let emm = o.as_ref()?.resource.emm.as_ref()?;
            Some((emm, craters.contains(&i)))
        });
        lists
            .chain(
                [&self.particle_emm, &self.trace_emm]
                    .into_iter()
                    .flatten()
                    .map(|emm| (emm, false)),
            )
            .flat_map(|(emm, carves)| emm.materials.iter().map(move |m| (m, carves)))
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FallbackUniform {
    view_proj: [[f32; 4]; 4],
    color_tint: [f32; 4],
}

/// A model that is only drawn into the shadow map.
struct ShadowModel {
    bind_group: wgpu::BindGroup,
    indices: Range<u32>,
    base_vertex: i32,
}

/// Draws the [`ShadowModel`]s. The game's shaders for them can leave out what is
/// transparent in the texture, but only from the material's `AlphaTest` on, which
/// none of these materials has. The texture of the Flying Nimbus has no alpha at all.
struct ShadowPipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl ShadowPipeline {
    fn new(device: &wgpu::Device, targets: &SceneTargets) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx-shadow-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let vertices = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VfxVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        };
        let pipeline = (targets.shadow).caster_pipeline(
            device,
            "vfx-shadow",
            "vs_effect",
            None,
            vertices,
            &layout,
        );
        Self { layout, pipeline }
    }

    fn model(&self, device: &wgpu::Device, draw: &PreparedDraw) -> ShadowModel {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("vfx-shadow"),
            contents: bytemuck::bytes_of(&draw.model.to_cols_array()),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        ShadowModel {
            bind_group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("vfx-shadow-bg"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            }),
            indices: draw.first_index..draw.first_index + draw.index_count,
            base_vertex: draw.base_vertex,
        }
    }
}

struct FallbackPipelines {
    bgl: wgpu::BindGroupLayout,
    opaque: wgpu::RenderPipeline,
    alpha: wgpu::RenderPipeline,
    additive: wgpu::RenderPipeline,
    subtract: wgpu::RenderPipeline,
}

impl FallbackPipelines {
    fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        low_rez: bool,
    ) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx-fallback-bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vfx-fallback-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/vfx_fallback.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vfx-fallback-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let make = |label, blend: Blend| {
            let state = MaterialState {
                blend,
                low_rez,
                ..MaterialState::from_emm(None)
            };
            let blend_state = state.blend_state();
            const ATTRIBS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Float32x3,
                2 => Float32x3,
                3 => Float32x2,
                4 => Float32x2,
                5 => Float32x4,
            ];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<VfxVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &ATTRIBS,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[
                        Some(wgpu::ColorTargetState {
                            format: color_format,
                            blend: Some(blend_state),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                        Some(wgpu::ColorTargetState {
                            format: color_format,
                            blend: Some(blend_state),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                    ],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(blend == Blend::Opaque),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            opaque: make("vfx-fb-opaque", Blend::Opaque),
            alpha: make("vfx-fb-alpha", Blend::Alpha),
            additive: make("vfx-fb-add", Blend::Additive),
            subtract: make("vfx-fb-sub", Blend::Subtract),
            bgl,
        }
    }

    fn for_blend(&self, b: Blend) -> &wgpu::RenderPipeline {
        match b {
            Blend::Opaque => &self.opaque,
            Blend::Alpha => &self.alpha,
            Blend::Additive => &self.additive,
            Blend::Subtract => &self.subtract,
        }
    }
}

/// Key for caching a compiled `GameDraw` for a VFX material + texture binding.
/// `slot` separates multiple simultaneous draws using the same material so their
/// per-draw uniform buffers (`model`, `elapsed_time`, `.mat.ema`) never alias.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VfxDrawKey {
    package_key: (i16, i32),
    pool: u8, // 0=Object, 1=Particle ([`PARTICLE_POOL`]), 2=Trace
    resource_index: usize,
    material_name: String,
    textures: [Option<DrawTexture>; 2],
    slot: u16,
}

/// [`VfxDrawKey::pool`] of the particles.
const PARTICLE_POOL: u8 = 1;

/// A texture of a draw and how its U and V repeat.
type DrawTexture = (u8, [TextureAddress; 2]);

struct CachedVfxDraw {
    game: Option<GameDraw>,
    /// How to draw it as a crater, once it is one.
    carve: Option<[wgpu::RenderPipeline; 4]>,
    fallback_blend: Blend,
    fallback_tint: [f32; 4],
    fallback_tex_idx: Option<usize>,
    /// What depends on the place and the time of the draw. Particles use
    /// [`VfxSystem::particle_shared`] instead.
    shared: SharedCbuffers,
}

struct PreparedDraw {
    key: VfxDrawKey,
    /// [`draw_layer`] of the material.
    layer: (SubScene, u8),
    /// Which crater it belongs to; those are drawn by [`VfxSystem::draw_craters`].
    crater: Option<usize>,
    order: f32,
    model: Mat4,
    elapsed_time: f32,
    /// [`FrameConstants::object_color`].
    color: Vec4,
    /// Has [`flags24::CHARA_LIGHT`].
    chara_light: bool,
    anim: MaterialAnimOverrides,
    tiles: Vec<[f32; 2]>,
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
}

/// Active VFX manager & WebGPU renderer owned by [`crate::Renderer`].
pub struct VfxSystem {
    packages: HashMap<(i16, i32), PackageGpu>,
    particles: Vec<ParticleInstance>,
    traces: Vec<TraceInstance>,
    objects: Vec<ObjectInstance>,
    color_fades: HashMap<u32, OwnerColorFades>,
    lights: Vec<LightInstance>,
    active_lights: Vec<ActiveVfxLight>,
    rng: VfxRng,
    scene_textures: SceneTextures,
    scene_depth: SceneDepth,
    scene_color: SceneColor,
    white_view: wgpu::TextureView,
    _white_tex: wgpu::Texture,
    /// What toon shaded objects add by their normal ([`crate::game_shader::TextureRole::EnvironmentToon`]).
    environment_toon: wgpu::TextureView,
    samplers: Samplers,
    fallback: FallbackPipelines,
    fallback_low_rez: FallbackPipelines,
    shadow: ShadowPipeline,
    draw_cache: HashMap<VfxDrawKey, CachedVfxDraw>,
    /// The constants without material values of all particles. They are the
    /// same for each, because the vertices are in world space.
    particle_shared: SharedCbuffers,
    fallback_buffers: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    vertex_cap: usize,
    index_cap: usize,
    prepared: Vec<PreparedDraw>,
    shadow_models: Vec<ShadowModel>,
}

impl VfxSystem {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, targets: &SceneTargets) -> Self {
        let white_img = texture::plain([255; 4]);
        let white_tex = texture::upload(device, queue, "vfx-white", &white_img, false);
        let white_view = white_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let environment_toon = environment_toon_view(device, queue, None);
        let scene_color = SceneColor::new(device, targets.color_format);
        let vertex_cap = 4096;
        let index_cap = 8192;
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx-dynamic-vb"),
            size: (vertex_cap * std::mem::size_of::<VfxVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx-dynamic-ib"),
            size: (index_cap * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            packages: HashMap::new(),
            particles: Vec::new(),
            traces: Vec::new(),
            objects: Vec::new(),
            color_fades: HashMap::new(),
            lights: Vec::new(),
            active_lights: Vec::new(),
            rng: VfxRng(0x5EED_1234),
            scene_textures: SceneTextures::new(device, queue, targets.shadow),
            scene_depth: targets.depth.clone(),
            scene_color,
            white_view,
            _white_tex: white_tex,
            environment_toon,
            samplers: Samplers::new(device),
            fallback: FallbackPipelines::new(
                device,
                targets.color_format,
                targets.depth_format,
                false,
            ),
            fallback_low_rez: FallbackPipelines::new(
                device,
                targets.color_format,
                targets.depth_format,
                true,
            ),
            shadow: ShadowPipeline::new(device, targets),
            draw_cache: HashMap::new(),
            particle_shared: SharedCbuffers::default(),
            fallback_buffers: Vec::new(),
            vertex_buffer,
            index_buffer,
            vertex_cap,
            index_cap,
            prepared: Vec::new(),
            shadow_models: Vec::new(),
        }
    }

    /// Takes over the environment toon texture of a new stage.
    pub fn set_environment_toon(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: Option<&DdsImage>,
    ) {
        self.environment_toon = environment_toon_view(device, queue, image);
        // Its bind groups hold the old one.
        self.draw_cache.clear();
    }

    /// Uploads a parsed `.eepk` package to the GPU.
    pub fn load_package(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        asset: &VfxPackageAsset,
    ) {
        let upload_list = |prefix: &str, imgs: &[DdsImage]| {
            let mut texs = Vec::with_capacity(imgs.len());
            let mut views = Vec::with_capacity(imgs.len());
            for (i, img) in imgs.iter().enumerate() {
                let t = texture::upload(device, queue, &format!("{prefix}-{i}"), img, false);
                views.push(t.create_view(&wgpu::TextureViewDescriptor::default()));
                texs.push(t);
            }
            (texs, views)
        };

        let (particle_textures, particle_views) =
            upload_list(&format!("{}-ptcl", asset.name), &asset.particle_textures);
        let (trace_textures, trace_views) =
            upload_list(&format!("{}-trc", asset.name), &asset.trace_textures);

        let objects: Vec<Option<ObjectGpuResources>> = asset
            .objects
            .iter()
            .enumerate()
            .map(|(idx, opt)| {
                let obj = opt.as_ref()?;
                let (texs, views) = upload_list(&format!("{}-obj{idx}", asset.name), &obj.textures);
                let mat_names = obj
                    .emm
                    .as_ref()
                    .map(|e| e.materials.iter().map(|m| m.name.clone()).collect())
                    .unwrap_or_default();
                Some(ObjectGpuResources {
                    resource: Arc::new(EmoResource {
                        emo: Arc::clone(&obj.emo),
                        obj_motion: obj.obj_motion.clone(),
                        mat_motion: obj.mat_motion.clone(),
                        material_names: mat_names,
                        emm: obj.emm.clone(),
                    }),
                    emm: obj.emm.clone(),
                    _textures: texs,
                    views,
                })
            })
            .collect();

        log::info!(
            "VFX package {} {:?}: {} effects, {} ptcl ({} tex), {} trc ({} tex), {} obj, {} cf, {} light",
            asset.name,
            asset.key,
            asset.eepk.effects.iter().flatten().count(),
            asset.particles.iter().flatten().count(),
            particle_views.len(),
            asset.traces.iter().flatten().count(),
            trace_views.len(),
            objects.iter().flatten().count(),
            asset.color_fades.iter().flatten().count(),
            asset.lights.iter().flatten().count(),
        );

        self.packages.insert(
            asset.key,
            PackageGpu {
                eepk: asset.eepk.clone(),
                particles: asset.particles.clone(),
                particle_emm: asset.particle_emm.clone(),
                _particle_textures: particle_textures,
                particle_views,
                traces: asset.traces.clone(),
                trace_emm: asset.trace_emm.clone(),
                _trace_textures: trace_textures,
                trace_views,
                objects,
                color_fades: asset.color_fades.clone(),
                lights: asset.lights.clone(),
            },
        );
    }

    /// Lets go of all packages but those to `keep`. Nothing of the others may
    /// still be active.
    pub fn unload_packages(&mut self, keep: impl Fn((i16, i32)) -> bool) {
        self.packages.retain(|key, _| keep(*key));
        self.draw_cache.retain(|draw, _| keep(draw.package_key));
        self.prepared.retain(|draw| keep(draw.key.package_key));
    }

    /// Clears all active VFX instances (e.g. on stage reload or battle reset).
    pub fn clear_active(&mut self) {
        self.particles.clear();
        self.traces.clear();
        self.objects.clear();
        self.color_fades.clear();
        self.lights.clear();
        self.active_lights.clear();
    }

    /// Ends every effect at once, but for those whose owner is to `stay`.
    pub fn end_all_but(&mut self, stay: impl Fn(u32) -> bool) {
        let stays = |t: &EffectTransform| t.owner_id.is_some_and(&stay);
        self.particles.retain(|p| stays(&p.transform));
        self.traces.retain(|t| stays(&t.transform));
        self.objects.retain(|o| stays(&o.transform));
        self.lights.retain(|l| stays(&l.transform));
        self.color_fades.retain(|owner, _| stay(*owner));
    }

    /// Gets the shaders of every effect that is loaded ready, so that the first time one shows
    /// does not hold up the battle.
    pub fn warm_up(
        &self,
        device: &wgpu::Device,
        shaders: &mut GameShaderCache,
        meanwhile: &mut dyn FnMut(),
    ) {
        let materials = self.packages.values().flat_map(PackageGpu::materials);
        let materials = materials.filter(|(m, _)| !m.shader.is_empty() && !is_shadow(m));
        let draws = materials.flat_map(|(material, carves)| {
            let state = MaterialState::on(VertexSource::Vfx, Some(material));
            let steps = CarveStep::ALL.into_iter().filter(move |_| carves);
            std::iter::once(None)
                .chain(steps.map(Some))
                .map(move |carve| {
                    let state = MaterialState { carve, ..state };
                    (material.shader.as_str(), VertexSource::Vfx, state)
                })
        });
        shaders.warm_up(device, draws, meanwhile);
    }

    /// Spawns every `SpawnEntry` of `(bank, package_id, effect_id)`.
    pub fn play(
        &mut self,
        params: &PlayVfxParams,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
    ) {
        let key = (params.bank, params.package_id);
        let Some(pkg) = self.packages.get(&key) else {
            return;
        };
        let Some(effect) = pkg.eepk.effect(params.effect_id as usize) else {
            return;
        };
        // One effect for each kind of ground.
        let by_ground = effect.by_ground && params.bank == STAGE_BANK;
        let (effect, ground_height) = if by_ground {
            let kind = params.ground.map_or(0, |g| g.kind);
            let Some(effect) = pkg.eepk.effect((params.effect_id + kind) as usize) else {
                return;
            };
            let height = params.ground.and_then(|g| g.height);
            (effect, height.unwrap_or(NO_GROUND))
        } else {
            (effect, params.ground_height)
        };
        let owner = params.owner_id.and_then(|id| owners.get(&id));
        log::debug!("Effect {} of {key:?} at {}", effect.id, params.place);

        for spawn in &effect.spawns {
            let Some(kind) = spawn.pool_kind() else {
                continue;
            };
            let res_idx = spawn.resource_index as usize;
            let mut tf = EffectTransform::new(
                spawn.clone(),
                params.owner_id,
                params.place,
                params.direction,
                params.extra_euler,
                ground_height,
                owner,
                camera,
                &mut self.rng,
            );
            if let Some(scale) = params.scale {
                tf.set_play_scale(scale, camera);
            }
            let over_a_void = by_ground
                && spawn.flags20 & flags20::ON_GROUND != 0
                && spawn.flags24 & flags24::FADE_NEAR_FAR == 0
                && ground_height + 2.0 < params.place.y;
            // Those of the stage's objects stay, for when the camera comes closer.
            let too_far =
                params.bank != battle::STAGE_OBJECT_BANK && tf.is_outside_lod_range(camera);
            if over_a_void || too_far {
                continue;
            }
            match kind {
                PoolKind::Particle => {
                    if let Some(Some(emp)) = pkg.particles.get(res_idx) {
                        // `ParticleContainer::vf00`.
                        if spawn.bone_name.is_none()
                            && let Some(near) = self.particles.iter_mut().find(|p| {
                                let place = p.transform.world_matrix.w_axis.truncate();
                                p.replaceable
                                    && p.transform.visible
                                    && p.time_left.is_none()
                                    && p.package_key == key
                                    && p.effect_id == params.effect_id
                                    && place.distance_squared(params.place) < 4.0
                            })
                        {
                            near.time_left = Some(REPLACE_FRAMES);
                        }
                        let seed = self.rng.next_u32();
                        let mut particle = ParticleInstance::new(
                            params.effect_id,
                            key,
                            res_idx,
                            tf,
                            Arc::clone(emp),
                            seed,
                        );
                        particle.replaceable = params.replace_near;
                        self.particles.push(particle);
                    }
                }
                PoolKind::Trace => {
                    if let Some(Some(etr)) = pkg.traces.get(res_idx) {
                        self.traces.push(TraceInstance::new(
                            params.effect_id,
                            key,
                            res_idx,
                            tf,
                            Arc::clone(etr),
                        ));
                    }
                }
                PoolKind::Object => {
                    if let Some(Some(obj)) = pkg.objects.get(res_idx) {
                        self.objects.push(ObjectInstance::new(
                            params.effect_id,
                            key,
                            res_idx,
                            tf,
                            Arc::clone(&obj.resource),
                        ));
                    }
                }
                PoolKind::ColorFade => {
                    if let Some(owner_id) = params.owner_id
                        && let Some(Some(ecf)) = pkg.color_fades.get(res_idx)
                    {
                        self.color_fades
                            .entry(owner_id)
                            .or_default()
                            .push(ColorFadeInstance::new(
                                params.effect_id,
                                key,
                                spawn,
                                Arc::clone(ecf),
                            ));
                    }
                }
                PoolKind::Light => {
                    if let Some(Some(ema)) = pkg.lights.get(res_idx) {
                        self.lights.push(LightInstance::new(
                            params.effect_id,
                            key,
                            tf,
                            Arc::clone(ema),
                        ));
                    }
                }
            }
        }
    }

    /// Stops all effects belonging to `owner_id` (optionally filtered by `(bank, package_id, effect_id)`).
    pub fn stop_effect(
        &mut self,
        owner_id: u32,
        package_key: Option<(i16, i32)>,
        effect_id: Option<u32>,
        mode: i32,
    ) {
        for p in &mut self.particles {
            if p.transform.owner_id == Some(owner_id)
                && package_key.is_none_or(|k| p.package_key == k)
                && effect_id.is_none_or(|id| p.effect_id == id)
            {
                p.transform.release_or_stop(mode);
                if p.transform.stopped {
                    p.stop();
                }
            }
        }
        for t in &mut self.traces {
            if t.transform.owner_id == Some(owner_id)
                && package_key.is_none_or(|k| t.package_key == k)
                && effect_id.is_none_or(|id| t.effect_id == id)
            {
                t.transform.release_or_stop(mode);
                if t.transform.stopped {
                    t.stop();
                }
            }
        }
        for o in &mut self.objects {
            if o.transform.owner_id == Some(owner_id)
                && package_key.is_none_or(|k| o.package_key == k)
                && effect_id.is_none_or(|id| o.effect_id == id)
            {
                o.transform.release_or_stop(mode);
            }
        }
        for l in &mut self.lights {
            if l.transform.owner_id == Some(owner_id)
                && package_key.is_none_or(|k| l.package_key == k)
                && effect_id.is_none_or(|id| l.effect_id == id)
            {
                l.transform.release_or_stop(mode);
            }
        }
        if let Some(cf) = self.color_fades.get_mut(&owner_id) {
            cf.stop(package_key, effect_id, mode);
        }
    }

    /// `Manager::SetFlag4` and `ClearFlag4`: hides an effect of a fighter or shows it again.
    /// Its time goes on meanwhile.
    pub fn set_effect_unseen(
        &mut self,
        owner_id: u32,
        package_key: (i16, i32),
        effect_id: u32,
        unseen: bool,
    ) {
        let wanted = (Some(owner_id), package_key, effect_id);
        for p in &mut self.particles {
            if (p.transform.owner_id, p.package_key, p.effect_id) == wanted {
                p.transform.set_unseen(unseen);
            }
        }
        for t in &mut self.traces {
            if (t.transform.owner_id, t.package_key, t.effect_id) == wanted {
                t.transform.set_unseen(unseen);
            }
        }
        for o in &mut self.objects {
            if (o.transform.owner_id, o.package_key, o.effect_id) == wanted {
                o.transform.set_unseen(unseen);
            }
        }
        for l in &mut self.lights {
            if (l.transform.owner_id, l.package_key, l.effect_id) == wanted {
                l.transform.set_unseen(unseen);
            }
        }
    }

    /// Makes the lights of an effect of a fighter stronger or weaker for fighters.
    pub fn set_chara_light_strength(
        &mut self,
        owner_id: u32,
        package_key: (i16, i32),
        effect_id: u32,
        strength: f32,
    ) {
        let wanted = (Some(owner_id), package_key, effect_id);
        for l in &mut self.lights {
            if (l.transform.owner_id, l.package_key, l.effect_id) == wanted {
                l.chara_strength = strength;
            }
        }
    }

    /// `Effect::vf09`: keeps effects from following their owner for some frames.
    pub fn hold_effect(
        &mut self,
        owner_id: u32,
        package_key: (i16, i32),
        effect_id: Option<u32>,
        hold: u32,
        frames: f32,
    ) {
        let particles = self
            .particles
            .iter_mut()
            .map(|p| (p.package_key, p.effect_id, &mut p.transform));
        let traces = self
            .traces
            .iter_mut()
            .map(|t| (t.package_key, t.effect_id, &mut t.transform));
        let objects = self
            .objects
            .iter_mut()
            .map(|o| (o.package_key, o.effect_id, &mut o.transform));
        for (key, id, transform) in particles.chain(traces).chain(objects) {
            if transform.owner_id == Some(owner_id)
                && key == package_key
                && effect_id.is_none_or(|wanted| id == wanted)
            {
                transform.hold(hold, frames);
            }
        }
    }

    /// Advances all active VFX by `delta_frames` (1.0 = one 60fps tick).
    pub fn update(
        &mut self,
        delta_frames: f32,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
    ) {
        for p in &mut self.particles {
            let owner = p.transform.owner_id.and_then(|id| owners.get(&id));
            let step = p.transform.update(delta_frames, owner, camera);
            p.update(step);
            if let Some(left) = &mut p.time_left {
                *left -= delta_frames;
                p.finished |= *left <= 0.0;
            }
        }
        self.particles.retain(|p| !p.finished);

        for t in &mut self.traces {
            let owner = t.transform.owner_id.and_then(|id| owners.get(&id));
            let step = t.transform.update(delta_frames, owner, camera);
            t.update(step, owner, camera);
        }
        self.traces.retain(|t| !t.finished);

        for o in &mut self.objects {
            let owner = o.transform.owner_id.and_then(|id| owners.get(&id));
            let step = o.transform.update(delta_frames, owner, camera);
            o.update(step);
        }
        self.objects.retain(|o| !o.finished);

        for (owner, cf) in &mut self.color_fades {
            match owners.get(owner) {
                Some(owner) => cf.update(delta_frames, owner.time_scale),
                None => cf.clear(),
            }
        }

        self.active_lights.clear();
        for l in &mut self.lights {
            let owner = l.transform.owner_id.and_then(|id| owners.get(&id));
            let step = l.transform.update(delta_frames, owner, camera);
            l.update(step);
            if let Some(active) = l.active_light() {
                self.active_lights.push(active);
            }
        }
        self.lights.retain(|l| !l.finished);
    }

    /// Reads this shadow map from now on.
    pub(crate) fn bind_shadow(&mut self, device: &wgpu::Device, map: &wgpu::TextureView) {
        for draw in self.draw_cache.values_mut() {
            if let Some(game) = &mut draw.game {
                game.bind_shadow(device, map);
            }
        }
    }

    /// Active VFX dynamic point lights evaluated on the last [`Self::update`].
    pub fn active_lights(&self) -> &[ActiveVfxLight] {
        &self.active_lights
    }

    /// The `#ECF` fade colors that a material of a fighter has now (feeds
    /// `CharaGpu::update_game_constants_with_fade`).
    pub fn fighter_fade(&self, fighter_id: u32, material: &str) -> FadeColors {
        self.color_fades
            .get(&fighter_id)
            .map(|fades| fades.evaluate(material))
            .unwrap_or_default()
    }

    /// Builds dynamic vertex/index buffers and updates shader constant buffers for this frame.
    /// The effects of the `hidden` owners are left out (`MobVfxOwner::IsVisible`).
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneView,
        camera: &VfxCamera,
        hidden: &[u32],
        mut game_shaders: Option<&mut GameShaderCache>,
    ) {
        self.prepared.clear();
        self.fallback_buffers.clear();
        self.shadow_models.clear();
        let is_shown = |owner: Option<u32>| owner.is_none_or(|id| !hidden.contains(&id));
        let mut vertices: Vec<VfxVertex> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        type DrawSlotKey = ((i16, i32), u8, usize, String, [Option<DrawTexture>; 2]);
        let mut slot_counts: HashMap<DrawSlotKey, u16> = HashMap::new();
        let mut alloc_key = |package_key: (i16, i32),
                             pool: u8,
                             resource_index: usize,
                             material_name: String,
                             textures: [Option<DrawTexture>; 2]| {
            let base = (
                package_key,
                pool,
                resource_index,
                material_name.clone(),
                textures,
            );
            let slot = *slot_counts
                .entry(base)
                .and_modify(|c| *c = c.saturating_add(1))
                .or_insert(0);
            VfxDrawKey {
                package_key,
                pool,
                resource_index,
                material_name,
                textures,
                slot,
            }
        };

        // Inside a [`draw_layer`] the particles come first, then the objects and traces from the
        // farthest to the nearest
        // (`ParticleContainer.cpp:616` with priority 0, `EmGeDeviceContext::SetPriorityUserDepth`).
        let view_proj = scene.projection * scene.view;
        let depth = |matrix: &Mat4| scene.view.transform_point3(matrix.w_axis.truncate()).z;

        // 1. `#EMO` Objects
        let shown = (self.objects.iter())
            .filter(|o| is_shown(o.transform.owner_id) && !o.has_flag(flags24::GRASS));
        let count = shown.clone().filter(|o| o.has_flag(flags24::CARVE)).count();
        // The newest ones stay.
        let mut craters = (0..count).map(|i| i.checked_sub(count.saturating_sub(MAX_CRATERS)));
        for obj in shown {
            let crater = if obj.has_flag(flags24::CARVE) {
                let Some(crater) = craters.next().flatten() else {
                    continue;
                };
                Some(crater)
            } else {
                None
            };
            let order = -depth(&obj.transform.world_matrix);
            let batches = obj.build_meshes();
            let elapsed = obj.elapsed_normalized();
            for b in batches {
                let base_vertex = vertices.len() as i32;
                let first_index = indices.len() as u32;
                let index_count = b.indices.len() as u32;
                vertices.extend_from_slice(&b.vertices);
                indices.extend_from_slice(&b.indices);
                let textures = [0, 1].map(|i| {
                    let def = b.tex_defs.get(i)?;
                    Some((def.texture_index, [def.address_u(), def.address_v()]))
                });
                let key = alloc_key(
                    obj.package_key,
                    0,
                    obj.resource_index,
                    b.material_name,
                    textures,
                );
                let tiles: Vec<[f32; 2]> =
                    b.tex_defs.iter().map(|t| [t.tile_u, t.tile_v]).collect();
                self.prepared.push(PreparedDraw {
                    key,
                    layer: (SubScene::Main, 0),
                    crater,
                    order,
                    model: obj.transform.world_matrix,
                    elapsed_time: elapsed,
                    color: obj.color(),
                    chara_light: obj.has_flag(flags24::CHARA_LIGHT),
                    anim: b.anim,
                    tiles,
                    first_index,
                    index_count,
                    base_vertex,
                });
            }
        }

        // 2. `#ETR` Traces
        for trc in (self.traces.iter()).filter(|t| is_shown(t.transform.owner_id)) {
            let order = -depth(&trc.transform.world_matrix);
            let batches = trc.build_batches();
            let elapsed = trc.elapsed_normalized();
            let emm = self
                .packages
                .get(&trc.package_key)
                .and_then(|p| p.trace_emm.as_ref());
            for b in batches {
                let base_vertex = vertices.len() as i32;
                let first_index = indices.len() as u32;
                let index_count = b.indices.len() as u32;
                vertices.extend_from_slice(&b.vertices);
                indices.extend_from_slice(&b.indices);
                let mat_name = emm
                    .and_then(|e| {
                        (b.material_index >= 0)
                            .then(|| e.materials.get(b.material_index as usize))
                            .flatten()
                    })
                    .map(|m| m.name.clone())
                    .unwrap_or_default();
                let textures = [0, 1].map(|i| b.textures.get(i).copied());
                let key = alloc_key(trc.package_key, 2, 0, mat_name, textures);
                self.prepared.push(PreparedDraw {
                    key,
                    layer: (SubScene::Main, 0),
                    crater: None,
                    order,
                    model: trc.matrix(),
                    elapsed_time: elapsed,
                    color: Vec4::ONE,
                    chara_light: false,
                    anim: MaterialAnimOverrides::default(),
                    tiles: Vec::new(),
                    first_index,
                    index_count,
                    base_vertex,
                });
            }
        }

        // 3. `#EMP` Particles (vertices are already in world space)
        let mut particles: Vec<&ParticleInstance> = (self.particles.iter())
            .filter(|p| is_shown(p.transform.owner_id))
            .collect();
        particles.sort_by(|a, b| {
            depth(&b.transform.world_matrix).total_cmp(&depth(&a.transform.world_matrix))
        });
        for ptcl in particles {
            let batches = ptcl.build_batches(camera);
            let emm = self
                .packages
                .get(&ptcl.package_key)
                .and_then(|p| p.particle_emm.as_ref());
            for b in batches {
                let material = emm.and_then(|e| {
                    let index = usize::try_from(b.material_index).ok()?;
                    e.materials.get(index)
                });
                if !material.is_some_and(is_on_screen) && !is_in_view(view_proj, &b.vertices) {
                    continue;
                }
                let base_vertex = vertices.len() as i32;
                let first_index = indices.len() as u32;
                let index_count = b.indices.len() as u32;
                vertices.extend_from_slice(&b.vertices);
                indices.extend_from_slice(&b.indices);
                let mat_name = material.map(|m| m.name.clone()).unwrap_or_default();
                let key = alloc_key(ptcl.package_key, PARTICLE_POOL, 0, mat_name, b.textures);
                self.prepared.push(PreparedDraw {
                    key,
                    layer: (SubScene::Main, 0),
                    crater: None,
                    order: f32::NEG_INFINITY,
                    model: Mat4::IDENTITY,
                    elapsed_time: 0.0,
                    color: Vec4::ONE,
                    chara_light: false,
                    anim: MaterialAnimOverrides::default(),
                    tiles: Vec::new(),
                    first_index,
                    index_count,
                    base_vertex,
                });
            }
        }

        for draw in &mut self.prepared {
            draw.layer = draw_layer(lookup_material(&self.packages, &draw.key));
        }
        self.prepared
            .sort_by(|a, b| (a.layer.cmp(&b.layer)).then(a.order.total_cmp(&b.order)));

        if vertices.is_empty() || indices.is_empty() {
            return;
        }

        // Grow dynamic buffers if needed
        if vertices.len() > self.vertex_cap {
            self.vertex_cap = vertices.len().next_power_of_two();
            self.vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vfx-dynamic-vb"),
                size: (self.vertex_cap * std::mem::size_of::<VfxVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if indices.len() > self.index_cap {
            self.index_cap = indices.len().next_power_of_two();
            self.index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vfx-dynamic-ib"),
                size: (self.index_cap * std::mem::size_of::<u32>()) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        queue.write_buffer(&self.index_buffer, 0, bytemuck::cast_slice(&indices));

        // Build/update shader draws
        let mut particles_are_filled = false;
        for draw in &self.prepared {
            if draw.layer.0 == SubScene::Shadow {
                self.shadow_models.push(self.shadow.model(device, draw));
                continue;
            }
            let key = &draw.key;
            if !self.draw_cache.contains_key(key) {
                let cached = build_cached_draw(
                    device,
                    &self.packages,
                    key,
                    &draw.tiles,
                    &self.scene_textures,
                    &self.scene_depth,
                    &self.scene_color,
                    &self.white_view,
                    &self.environment_toon,
                    &self.samplers,
                    &mut self.particle_shared,
                    game_shaders.as_deref_mut(),
                );
                // It may use buffers that were not there yet.
                particles_are_filled = false;
                self.draw_cache.insert(key.clone(), cached);
            }
            let cached = self.draw_cache.get_mut(key).unwrap();
            let frame = FrameConstants {
                view: scene.view,
                projection: scene.projection,
                model: draw.model,
                eye: scene.eye,
                shadow: &scene.shadow,
                lighting: scene.lighting,
                light: if draw.chara_light {
                    scene.lighting.chara_light_world(scene.view)
                } else {
                    scene.lighting.stage_light
                },
                hemisphere: crate::lighting::HemisphereLight::VFX,
                time: scene.time,
                elapsed_time: draw.elapsed_time,
                object_color: draw.color,
                fade: FadeColors::default(),
                sub_buffer: Default::default(),
                dyn_toon: crate::lighting::CharaDynToonLight::OFF,
                glare_target: GlareTarget::Vfx,
                screen: scene.screen,
                skin: &[],
                overrides: scene.overrides,
            };
            if let Some(g) = &mut cached.game {
                if draw.crater.is_some() && cached.carve.is_none() {
                    cached.carve = Some(g.carve_pipelines(device));
                }
                g.set_anim_overrides(draw.anim);
                cached.shared.update(queue, &frame);
                if key.pool == PARTICLE_POOL && !particles_are_filled {
                    self.particle_shared.update(queue, &frame);
                    particles_are_filled = true;
                }
                g.update(queue, &frame);
            } else {
                let mvp = view_proj * draw.model;
                let u = FallbackUniform {
                    view_proj: mvp.to_cols_array_2d(),
                    color_tint: draw.anim.colors[0].unwrap_or(cached.fallback_tint),
                };
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("vfx-fb-u"),
                    contents: bytemuck::bytes_of(&u),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let view = lookup_tex_view(&self.packages, key, cached.fallback_tex_idx)
                    .unwrap_or(&self.white_view);
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("vfx-fb-bg"),
                    layout: &self.fallback.bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(
                                self.samplers.for_texture(key.textures[0]),
                            ),
                        },
                    ],
                });
                self.fallback_buffers.push((buf, bg));
            }
        }
    }

    /// Draws the models that are only there for their shadow into the shadow map.
    pub fn draw_shadow(&self, pass: &mut wgpu::RenderPass) {
        if self.shadow_models.is_empty() {
            return;
        }
        pass.set_pipeline(&self.shadow.pipeline);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for model in &self.shadow_models {
            pass.set_bind_group(1, &model.bind_group, &[]);
            pass.draw_indexed(model.indices.clone(), model.base_vertex, 0..1);
        }
    }

    /// Draws the prepared VFX of `sub_scene` into the render pass of its picture.
    pub fn draw(&self, pass: &mut wgpu::RenderPass, sub_scene: SubScene) {
        if self.prepared.is_empty() {
            return;
        }
        let fallback = match sub_scene {
            SubScene::Shadow | SubScene::Main => &self.fallback,
            SubScene::LowRez | SubScene::LowRezSmoke => &self.fallback_low_rez,
        };
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

        let mut fb_idx = 0usize;
        for draw in &self.prepared {
            let Some(cached) = self.draw_cache.get(&draw.key) else {
                continue;
            };
            // Counted in every picture: there is one for each draw without a game shader.
            let bind_group = cached.game.is_none().then(|| {
                fb_idx += 1;
                self.fallback_buffers.get(fb_idx - 1)
            });
            if draw.layer.0 != sub_scene || draw.crater.is_some() {
                continue;
            }
            let range = draw.first_index..draw.first_index + draw.index_count;
            if let Some(g) = &cached.game {
                pass.set_pipeline(&g.pipeline);
                pass.set_bind_group(0, &g.bind_group, &[]);
                pass.draw_indexed(range, draw.base_vertex, 0..1);
            } else if let Some(Some((_, bg))) = bind_group {
                pass.set_pipeline(fallback.for_blend(cached.fallback_blend));
                pass.set_bind_group(0, bg, &[]);
                pass.draw_indexed(range, draw.base_vertex, 0..1);
            }
        }
    }

    /// Cuts the craters into the scene, before anything that looks at its depth
    /// (`Common::DecalManager::BeginDrawCarvingDecal` and following).
    pub fn draw_craters(&self, pass: &mut wgpu::RenderPass) {
        let draws: Vec<_> = (self.prepared.iter())
            .filter_map(|draw| {
                let crater = draw.crater?;
                let cached = self.draw_cache.get(&draw.key)?;
                let bind_group = &cached.game.as_ref()?.bind_group;
                Some((crater, draw, cached.carve.as_ref()?, bind_group))
            })
            .collect();
        let Some(last) = draws.iter().map(|d| d.0).max() else {
            return;
        };
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut draw_step = |step: usize, crater: Option<usize>| {
            pass.set_stencil_reference(CarveStep::ALL[step].stencil_reference());
            for (_, draw, pipelines, bind_group) in
                draws.iter().filter(|d| crater.is_none_or(|c| d.0 == c))
            {
                pass.set_pipeline(&pipelines[step]);
                pass.set_bind_group(0, *bind_group, &[]);
                let range = draw.first_index..draw.first_index + draw.index_count;
                pass.draw_indexed(range, draw.base_vertex, 0..1);
            }
        };
        let paint = CarveStep::ALL.len() - 1;
        for crater in 0..=last {
            for step in 0..paint {
                draw_step(step, Some(crater));
            }
        }
        draw_step(paint, None);
        pass.set_stencil_reference(0);
    }

    pub fn has_draws(&self) -> bool {
        !self.prepared.is_empty()
    }

    /// Whether anything is drawn into the smaller pictures.
    pub fn has_low_rez_draws(&self) -> bool {
        // Sorted by picture.
        self.prepared
            .last()
            .is_some_and(|d| d.layer.0 > SubScene::Main)
    }

    /// Captures the rendered scene color so refractive VFX shaders can sample
    /// `Texture_SamplerCurrentScene`.
    pub fn capture_scene_color(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
    ) {
        self.scene_color.capture(device, encoder, color);
    }

    pub fn active_counts(&self) -> (usize, usize, usize) {
        (self.particles.len(), self.traces.len(), self.objects.len())
    }
}

/// A sampler for every way that U and V can repeat.
struct Samplers(Vec<wgpu::Sampler>);

impl Samplers {
    const MODES: [TextureAddress; 3] = [
        TextureAddress::Wrap,
        TextureAddress::Mirror,
        TextureAddress::Clamp,
    ];

    fn new(device: &wgpu::Device) -> Self {
        let make = |u, v| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("vfx-sampler"),
                address_mode_u: address_mode(u),
                address_mode_v: address_mode(v),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            })
        };
        let pairs = Self::MODES
            .into_iter()
            .flat_map(|u| Self::MODES.map(|v| (u, v)));
        Self(pairs.map(|(u, v)| make(u, v)).collect())
    }

    fn for_modes(&self, [u, v]: [TextureAddress; 2]) -> &wgpu::Sampler {
        let index = |mode| Self::MODES.iter().position(|&m| m == mode).unwrap_or(0);
        &self.0[index(u) * Self::MODES.len() + index(v)]
    }

    fn for_texture(&self, texture: Option<DrawTexture>) -> &wgpu::Sampler {
        self.for_modes(texture.map_or([TextureAddress::Wrap; 2], |(_, address)| address))
    }

    fn clamp(&self) -> &wgpu::Sampler {
        self.for_modes([TextureAddress::Clamp; 2])
    }
}

fn lookup_material<'a>(
    packages: &'a HashMap<(i16, i32), PackageGpu>,
    key: &VfxDrawKey,
) -> Option<&'a EmmMaterial> {
    let pkg = packages.get(&key.package_key)?;
    let emm = match key.pool {
        0 => pkg
            .objects
            .get(key.resource_index)?
            .as_ref()?
            .emm
            .as_ref()?,
        1 => pkg.particle_emm.as_ref()?,
        2 => pkg.trace_emm.as_ref()?,
        _ => return None,
    };
    emm.find(&key.material_name).or_else(|| {
        (!key.material_name.is_empty())
            .then(|| emm.materials.first())
            .flatten()
    })
}

/// Whether the vertices of a material are places on the screen, from -1 to 1, and not in the
/// world: its vertex shader (`Vfx2D_T1_VS`) passes them on as they are.
fn is_on_screen(material: &EmmMaterial) -> bool {
    material.shader == "Vfx2D"
}

/// Whether a model is only there for its shadow: the third custom flag stands for
/// the sub scene of the shadow map (`RenderPass::BeginFrame`).
fn is_shadow(material: &EmmMaterial) -> bool {
    const SHADOW: u32 = 4;
    let flags = material.param("CustomFlag").map_or(0.0, |p| p.as_f32());
    flags as u32 & SHADOW != 0
}

/// When a material is drawn (`Eva::EmMaterial::setPriority`): the low resolution effects have
/// sub scenes of their own that are put on the picture after the others (`taskProcLowRez`,
/// `taskProcLowRezComposite`), and inside a sub scene the passes go by blend type.
fn draw_layer(emm: Option<&EmmMaterial>) -> (SubScene, u8) {
    let on = |name| {
        emm.and_then(|m| m.param(name))
            .is_some_and(|p| p.as_f32() != 0.0)
    };
    let sub_scene = if emm.is_some_and(is_shadow) {
        SubScene::Shadow
    } else if on("LowRez") {
        SubScene::LowRez
    } else if on("LowRezSmoke") {
        SubScene::LowRezSmoke
    } else {
        SubScene::Main
    };
    let pass = match MaterialState::from_emm(emm).blend {
        Blend::Opaque => 0,
        Blend::Alpha => 1,
        Blend::Additive => 2,
        Blend::Subtract => 3,
    };
    (sub_scene, pass)
}

fn lookup_tex_view<'a>(
    packages: &'a HashMap<(i16, i32), PackageGpu>,
    key: &VfxDrawKey,
    idx: Option<usize>,
) -> Option<&'a wgpu::TextureView> {
    let idx = idx?;
    let pkg = packages.get(&key.package_key)?;
    match key.pool {
        0 => pkg
            .objects
            .get(key.resource_index)?
            .as_ref()?
            .views
            .get(idx),
        1 => pkg.particle_views.get(idx),
        2 => pkg.trace_views.get(idx),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_cached_draw(
    device: &wgpu::Device,
    packages: &HashMap<(i16, i32), PackageGpu>,
    key: &VfxDrawKey,
    tiles: &[[f32; 2]],
    scene: &SceneTextures,
    scene_depth: &SceneDepth,
    scene_color: &SceneColor,
    white: &wgpu::TextureView,
    environment_toon: &wgpu::TextureView,
    samplers: &Samplers,
    particle_shared: &mut SharedCbuffers,
    game_shaders: Option<&mut GameShaderCache>,
) -> CachedVfxDraw {
    let emm = lookup_material(packages, key);
    let state = MaterialState::from_emm(emm);
    let fallback_blend = if emm.is_some() {
        state.blend
    } else {
        Blend::Alpha
    };
    let fallback_tint = [
        emm.and_then(|m| m.param("MatCol0R"))
            .map_or(1.0, |p| p.as_f32()),
        emm.and_then(|m| m.param("MatCol0G"))
            .map_or(1.0, |p| p.as_f32()),
        emm.and_then(|m| m.param("MatCol0B"))
            .map_or(1.0, |p| p.as_f32()),
        emm.and_then(|m| m.param("MatCol0A"))
            .map_or(1.0, |p| p.as_f32()),
    ];
    // Slots without a texture of their own get the first one.
    let texture_of = |b: &toki_formats::dxbc::wgsl::ResourceBinding| {
        let name = b.name.as_deref().unwrap_or("");
        let slot = name
            .split_once("ImageSampler")
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .unwrap_or(b.register as usize);
        let texture = key.textures.get(slot).copied().flatten();
        texture.or(key.textures[0])
    };

    let mut own_shared = SharedCbuffers::default();
    let shared = if key.pool == PARTICLE_POOL {
        particle_shared
    } else {
        &mut own_shared
    };
    let game = emm
        .filter(|e| !e.shader.is_empty())
        .and_then(|e| game_shaders?.technique(device, &e.shader, VertexSource::Vfx))
        .and_then(|technique| {
            let mat = DrawMaterial {
                emm: emm.cloned(),
                tiles: tiles.to_vec(),
                mirrored: false,
                fighter: false,
                tint: None,
                anim: MaterialAnimOverrides::default(),
                battle_damage: None,
            };
            GameDraw::new(
                device,
                technique,
                mat,
                shared,
                scene,
                |b| {
                    let name = b.name.as_deref().unwrap_or("");
                    if name.ends_with("SamplerAlphaDepth") {
                        return Some(&scene_depth.view);
                    }
                    if name.ends_with("SamplerCurrentScene") {
                        return Some(&scene_color.view);
                    }
                    if name.ends_with("SamplerProjectionMap") {
                        return Some(&scene.empty);
                    }
                    if is_environment_toon(name) {
                        return Some(environment_toon);
                    }
                    let wanted = texture_of(b).map(|(index, _)| usize::from(index));
                    Some(lookup_tex_view(packages, key, wanted).unwrap_or(white))
                },
                |b| {
                    let name = b.name.as_deref().unwrap_or("");
                    if name.ends_with("SamplerCurrentScene")
                        || name.ends_with("SamplerAlphaDepth")
                        || is_environment_toon(name)
                    {
                        Some(samplers.clamp())
                    } else {
                        Some(samplers.for_texture(texture_of(b)))
                    }
                },
            )
        });

    CachedVfxDraw {
        game,
        carve: None,
        fallback_blend,
        fallback_tint,
        fallback_tex_idx: key.textures[0].map(|(index, _)| usize::from(index)),
        shared: own_shared,
    }
}

/// Whether a texture or sampler is the one of [`crate::game_shader::TextureRole::EnvironmentToon`].
fn is_environment_toon(name: &str) -> bool {
    name.ends_with("ImageSamplerTemp15")
}

/// Black, which adds nothing, without an image.
fn environment_toon_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: Option<&DdsImage>,
) -> wgpu::TextureView {
    let black = texture::plain([0, 0, 0, 255]);
    let image = image.unwrap_or(&black);
    texture::upload(device, queue, "vfx-environment-toon", image, false)
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// Whether vertices in world space can show up in the picture.
fn is_in_view(view_proj: Mat4, vertices: &[VfxVertex]) -> bool {
    let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for v in vertices {
        let position = Vec3::from(v.position);
        (min, max) = (min.min(position), max.max(position));
    }
    !vertices.is_empty() && box_in_view(view_proj, min, max)
}

#[cfg(test)]
mod tests {
    use toki_formats::emb::EmmParam;

    use super::*;

    /// The shadow of the Flying Nimbus (`KIN_Bas.emm`).
    fn shadow_material() -> EmmMaterial {
        let param = |name: &str, raw| EmmParam {
            name: name.into(),
            ty: 1,
            raw,
        };
        EmmMaterial {
            name: "shadow".into(),
            shader: "SHADOWMAP_ALPHAKILL".into(),
            params: vec![param("BackFace", 1), param("CustomFlag", 4)],
        }
    }

    #[test]
    fn only_the_third_custom_flag_makes_a_shadow() {
        let mut material = shadow_material();
        assert!(is_shadow(&material));
        assert_eq!(draw_layer(Some(&material)).0, SubScene::Shadow);
        for flag in [1, 2, 8, 32] {
            material.params[1].raw = flag;
            assert!(!is_shadow(&material));
        }
        material.params.pop();
        assert!(!is_shadow(&material));
    }

    #[test]
    fn low_resolution_effects_come_last_and_glowing_ones_after_plain_ones() {
        let layer = |names: &[&str], blend_type: f32| {
            let param = |name: &str, value: f32| EmmParam {
                name: name.into(),
                ty: 0,
                raw: value.to_bits(),
            };
            let mut params: Vec<_> = names.iter().map(|n| param(n, 1.0)).collect();
            params.push(param("AlphaBlendType", blend_type));
            draw_layer(Some(&EmmMaterial {
                name: String::new(),
                shader: String::new(),
                params,
            }))
        };
        let order = [
            draw_layer(Some(&shadow_material())),
            layer(&["AlphaBlend"], 0.0),
            layer(&["AlphaBlend"], 1.0),
            layer(&["AlphaBlend"], 2.0),
            layer(&["AlphaBlend", "LowRez"], 0.0),
            layer(&["AlphaBlend", "LowRez"], 1.0),
            layer(&["AlphaBlend", "LowRezSmoke"], 0.0),
        ];
        assert!(order.is_sorted_by(|a, b| a < b), "{order:?}");
    }
}
