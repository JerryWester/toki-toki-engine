//! Render-side WebGPU VFX particle (`#EMP`) and ribbon/trace (`#ETR`) engine.
//!
//! Strictly presentation-only (lives outside [`toki_sim::BattleWorld`]) so
//! deterministic simulation and rollback netcode remain completely unaffected.
//!
//! Renders into `SCENE_FORMAT` at the end of the main battle scene pass so VFX
//! depth-test against stage geometry and fighters and pass through `.spm`
//! post-processing (glare / color correction).

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use toki_formats::dds::RgbaImage;
use toki_formats::emb::EmmMaterial;
use toki_formats::vfx::{
    EepkAssetKind, EepkFile, EmpFile, EmpNode, EmpTexture, EmpTextureMode, EtrEmitter, EtrFile,
    EtrTextureMode, VfxPackage, emp_node_flag, emp_node_type, etr_flag,
};

use crate::camera::SceneTargets;
use crate::game_shader::write_mips;

/// Safety caps so pathological or rapid-fire effects never stall WebGPU/WASM.
const MAX_ACTIVE_EFFECTS: usize = 192;
const MAX_PARTICLES_PER_EMP: usize = 384;
const MAX_TRACE_NODES: usize = 64;
const MAX_FRAME_VERTICES: usize = 65_536;
const MAX_FRAME_INDICES: usize = 131_072;

/// Identifies a loaded `.eepk` package by `(bank, id)` matching `vfx_spec.ers`
/// and `BacEffect::eepk_type` / `skill_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VfxPackageKey {
    pub bank: u16,
    pub id: u32,
}

impl VfxPackageKey {
    /// Common battle effects (`data/vfx/cmn/BTL_CMN.eepk`, ERS group 0 id 0).
    pub const BTL_CMN: Self = Self { bank: 0, id: 0 };
    /// Battle auras (`data/vfx/cmn/BTL_AURA.eepk`, ERS group 0 id 1).
    pub const BTL_AURA: Self = Self { bank: 0, id: 1 };
    /// Knockdown / shared battle effects (`data/vfx/cmn/BTL_KDN.eepk`, ERS group 0 id 2).
    pub const BTL_KDN: Self = Self { bank: 0, id: 2 };
    /// Common battle effects 2 (`data/vfx/cmn/BTL_CMN2.eepk`, ERS group 0 id 6).
    pub const BTL_CMN2: Self = Self { bank: 0, id: 6 };
    /// Common battle effects 3 (`data/vfx/cmn/BTL_CMN3.eepk`, ERS group 0 id 9).
    pub const BTL_CMN3: Self = Self { bank: 0, id: 9 };
    /// Current stage background VFX (`data/vfx/bg/*/BG_*.eepk`, ERS group 1, `BacEffect::eepk_type == 1`).
    pub const STAGE: Self = Self { bank: 1, id: 0 };

    pub const fn new(bank: u16, id: u32) -> Self {
        Self { bank, id }
    }
}

/// Blend mode derived from `.ptcl.emm` / `.trc.emm` material parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VfxBlendMode {
    Alpha = 0,
    Additive = 1,
    Subtractive = 2,
}

#[derive(Debug, Clone, Copy)]
struct VfxMaterialInfo {
    blend: VfxBlendMode,
    depth_test: bool,
    color_scale: Vec4,
}

impl Default for VfxMaterialInfo {
    fn default() -> Self {
        Self {
            blend: VfxBlendMode::Additive,
            depth_test: true,
            color_scale: Vec4::ONE,
        }
    }
}

impl VfxMaterialInfo {
    fn from_emm(mat: Option<&EmmMaterial>) -> Self {
        let Some(m) = mat else {
            return Self::default();
        };
        let blend = if let Some(p) = m.param("AlphaBlendType") {
            match p.raw {
                0 => VfxBlendMode::Alpha,
                1 => VfxBlendMode::Additive,
                2 => VfxBlendMode::Subtractive,
                _ => VfxBlendMode::Alpha,
            }
        } else if m.param("AlphaBlend").is_some_and(|p| p.raw == 0) {
            VfxBlendMode::Alpha
        } else {
            let upper = m.shader.to_ascii_uppercase();
            if upper.contains("SUB") {
                VfxBlendMode::Subtractive
            } else if upper.contains("ADD") || m.name.to_ascii_uppercase().contains("ADD") {
                VfxBlendMode::Additive
            } else {
                VfxBlendMode::Alpha
            }
        };

        let depth_test = m.param("ZTestMask").is_none_or(|p| p.raw != 0);

        let glare = m.param("Glare").map_or(0.0, |p| p.as_f32());
        let boost = if glare > 0.0 {
            1.0 + (glare * 0.25).min(0.8)
        } else {
            1.0
        };
        let gr = m
            .param("GlareColR")
            .map_or(1.0, |p| p.as_f32().clamp(0.1, 2.0));
        let gg = m
            .param("GlareColG")
            .map_or(1.0, |p| p.as_f32().clamp(0.1, 2.0));
        let gb = m
            .param("GlareColB")
            .map_or(1.0, |p| p.as_f32().clamp(0.1, 2.0));
        let ga = m
            .param("GlareColA")
            .map_or(1.0, |p| p.as_f32().clamp(0.1, 2.0));

        Self {
            blend,
            depth_test,
            color_scale: Vec4::new(gr * boost, gg * boost, gb * boost, ga),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct VfxVertex {
    position: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

impl VfxVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x2,
        2 => Float32x4,
    ];

    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

struct UploadedTexture {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// GPU-resident resources for one decoded `.eepk` VFX package.
pub struct VfxPackageGpu {
    pub name: String,
    pub eepk: EepkFile,
    particles: Vec<Option<EmpFile>>,
    particle_mats: Vec<VfxMaterialInfo>,
    particle_textures: Vec<Option<UploadedTexture>>,
    traces: Vec<Option<EtrFile>>,
    trace_mats: Vec<VfxMaterialInfo>,
    trace_textures: Vec<Option<UploadedTexture>>,
}

impl VfxPackageGpu {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tex_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        pkg: &VfxPackage,
    ) -> Self {
        let upload = |img: &Option<RgbaImage>| -> Option<UploadedTexture> {
            let img = img.as_ref()?;
            Some(upload_vfx_texture(device, queue, tex_bgl, sampler, img))
        };

        let particle_mats = pkg
            .particle_materials
            .iter()
            .map(|m| VfxMaterialInfo::from_emm(m.as_ref()))
            .collect();
        let trace_mats = pkg
            .trace_materials
            .iter()
            .map(|m| VfxMaterialInfo::from_emm(m.as_ref()))
            .collect();

        let particle_textures = pkg.particle_textures.iter().map(upload).collect();
        let trace_textures = pkg.trace_textures.iter().map(upload).collect();

        Self {
            name: pkg.name.clone(),
            eepk: pkg.eepk.clone(),
            particles: pkg.particles.clone(),
            particle_mats,
            particle_textures,
            traces: pkg.traces.clone(),
            trace_mats,
            trace_textures,
        }
    }

    fn particle_material(&self, index: i16) -> VfxMaterialInfo {
        if index >= 0 {
            self.particle_mats
                .get(index as usize)
                .copied()
                .unwrap_or_default()
        } else {
            VfxMaterialInfo::default()
        }
    }

    fn trace_material(&self, index: i16) -> VfxMaterialInfo {
        if index >= 0 {
            self.trace_mats
                .get(index as usize)
                .copied()
                .unwrap_or_default()
        } else {
            VfxMaterialInfo::default()
        }
    }
}

/// Request to spawn an effect instance from a loaded `.eepk` package.
#[derive(Debug, Clone)]
pub struct VfxSpawnRequest {
    pub package: VfxPackageKey,
    pub effect_id: u32,
    /// Optional fighter ID to track each frame.
    pub owner_fighter: Option<u32>,
    /// Optional body bone slot (`0..35`) if attached to a fighter.
    pub bone_slot: Option<u16>,
    /// Initial world transform (used directly for unattached effects and as fallback).
    pub world_matrix: Mat4,
    /// Local position offset (from BAC Type `0x08`).
    pub offset_pos: Vec3,
    /// Local Euler rotation in radians (from BAC Type `0x08`).
    pub offset_rot: Vec3,
    /// Uniform scale multiplier.
    pub scale: f32,
}

impl Default for VfxSpawnRequest {
    fn default() -> Self {
        Self {
            package: VfxPackageKey::BTL_CMN,
            effect_id: 0,
            owner_fighter: None,
            bone_slot: None,
            world_matrix: Mat4::IDENTITY,
            offset_pos: Vec3::ZERO,
            offset_rot: Vec3::ZERO,
            scale: 1.0,
        }
    }
}

/// Callback interface providing live posed fighter/bone world matrices to [`VfxSystem`].
pub trait BoneMatrixLookup {
    fn fighter_root_matrix(&self, fighter_id: u32) -> Option<Mat4>;
    fn fighter_bone_by_name(&self, fighter_id: u32, name: &str) -> Option<Mat4>;
    fn fighter_bone_by_slot(&self, fighter_id: u32, slot: u16) -> Option<Mat4>;
}

// ----------------------------------------------------------------------------
// Live simulation structs (render-side only)
// ----------------------------------------------------------------------------

struct Rng(u32);

impl Rng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x.max(1);
        x
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() & 0x00FF_FFFF) as f32 / 16_777_216.0
    }

    fn signed_f32(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

struct LiveParticle {
    node_path: Vec<usize>,
    age: f32,
    life: f32,
    pos: Vec3,
    vel: Vec3,
    local_pos_prev: Vec3,
    size_offset: Vec3,
    color_offset: Vec4,
    angle: f32,
    angle_speed: f32,
    axis: Vec3,
    uv_rect: [f32; 4],
    uv_frame: usize,
    uv_time: f32,
    uv_scroll: Vec2,
    mirror_x: bool,
    mirror_y: bool,
    /// Small position history for `0x203` particle-trail nodes.
    history: Vec<Vec3>,
}

struct EmitterRuntime {
    node_path: Vec<usize>,
    age: f32,
    life: f32,
    emit_timer: f32,
    done: bool,
}

struct ActiveEmp {
    asset_index: usize,
    emitters: Vec<EmitterRuntime>,
    particles: Vec<LiveParticle>,
    spawn_local: Mat4,
    spawn_scale: f32,
    bone_name: String,
    attach_type: u8,
    delay_remaining: f32,
    started: bool,
}

struct TraceNode {
    pos: Vec3,
    right: Vec3,
    age: f32,
    life: f32,
}

struct TraceEmitterRuntime {
    emitter_index: usize,
    age: f32,
    spawn_accum: f32,
    last_pos: Option<Vec3>,
    uv_scroll: Vec2,
    nodes: Vec<TraceNode>,
    done: bool,
}

struct ActiveEtr {
    asset_index: usize,
    emitters: Vec<TraceEmitterRuntime>,
    spawn_local: Mat4,
    spawn_scale: f32,
    bone_name: String,
    attach_type: u8,
    delay_remaining: f32,
    started: bool,
}

enum ActiveSpawn {
    Emp(ActiveEmp),
    Etr(ActiveEtr),
}

struct ActiveEffect {
    handle: u64,
    package: VfxPackageKey,
    effect_id: u32,
    owner_fighter: Option<u32>,
    bone_slot: Option<u16>,
    base_matrix: Mat4,
    offset_matrix: Mat4,
    scale: f32,
    stopping: bool,
    spawns: Vec<ActiveSpawn>,
}

/// Lightweight world-space speed-line streak (used for boost dash / high-speed flight).
struct SpeedStreak {
    pos: Vec3,
    dir: Vec3,
    length: f32,
    width: f32,
    age: f32,
    life: f32,
    color: Vec4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct BatchKey {
    blend: VfxBlendMode,
    depth_test: bool,
    /// `None` uses the built-in soft radial/white texture.
    package: Option<VfxPackageKey>,
    is_trace: bool,
    tex_index: u16,
}

struct DrawBatch {
    key: BatchKey,
    first_index: u32,
    index_count: u32,
}

/// Render-side WebGPU VFX simulator & batched renderer.
pub struct VfxSystem {
    pipelines: [wgpu::RenderPipeline; 6],
    tex_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white_tex: UploadedTexture,
    soft_tex: UploadedTexture,
    packages: HashMap<VfxPackageKey, VfxPackageGpu>,
    effects: Vec<ActiveEffect>,
    speed_streaks: Vec<SpeedStreak>,
    next_handle: u64,
    rng: Rng,

    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    cpu_vertices: Vec<VfxVertex>,
    cpu_indices: Vec<u32>,
    batches: Vec<DrawBatch>,
}

impl VfxSystem {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, targets: &SceneTargets) -> Self {
        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx-tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("vfx-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vfx-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/vfx.wgsl").into()),
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vfx-pipeline-layout"),
            bind_group_layouts: &[Some(targets.camera_bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });

        let make_pipeline = |blend: VfxBlendMode, depth_test: bool| {
            let blend_state = match blend {
                VfxBlendMode::Alpha => wgpu::BlendState::ALPHA_BLENDING,
                VfxBlendMode::Additive => wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                },
                VfxBlendMode::Subtractive => wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::ReverseSubtract,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                },
            };

            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("vfx-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(VfxVertex::layout())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: targets.color_format,
                        blend: Some(blend_state),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: targets.depth_format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(if depth_test {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Always
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let pipelines = [
            make_pipeline(VfxBlendMode::Alpha, true),
            make_pipeline(VfxBlendMode::Additive, true),
            make_pipeline(VfxBlendMode::Subtractive, true),
            make_pipeline(VfxBlendMode::Alpha, false),
            make_pipeline(VfxBlendMode::Additive, false),
            make_pipeline(VfxBlendMode::Subtractive, false),
        ];

        let white_img = RgbaImage {
            width: 1,
            height: 1,
            mips: vec![vec![255, 255, 255, 255]],
        };
        let white_tex = upload_vfx_texture(device, queue, &tex_bgl, &sampler, &white_img);

        // Soft tapered 32x32 glow/streak fallback texture (used for procedural speed lines
        // and untextured particles).
        let mut soft_px = Vec::with_capacity(32 * 32 * 4);
        for y in 0..32 {
            let v = (y as f32 + 0.5) / 32.0 * 2.0 - 1.0;
            for x in 0..32 {
                let u = (x as f32 + 0.5) / 32.0 * 2.0 - 1.0;
                let d = (u * u + v * v).sqrt().clamp(0.0, 1.0);
                let a = ((1.0 - d) * (1.0 - d) * 255.0).round() as u8;
                soft_px.extend_from_slice(&[255, 255, 255, a]);
            }
        }
        let soft_img = RgbaImage {
            width: 32,
            height: 32,
            mips: vec![soft_px],
        };
        let soft_tex = upload_vfx_texture(device, queue, &tex_bgl, &sampler, &soft_img);

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx-vertices"),
            size: (MAX_FRAME_VERTICES * std::mem::size_of::<VfxVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx-indices"),
            size: (MAX_FRAME_INDICES * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipelines,
            tex_bgl,
            sampler,
            white_tex,
            soft_tex,
            packages: HashMap::new(),
            effects: Vec::new(),
            speed_streaks: Vec::new(),
            next_handle: 1,
            rng: Rng(0x5EED_1337),
            vertex_buffer,
            index_buffer,
            cpu_vertices: Vec::new(),
            cpu_indices: Vec::new(),
            batches: Vec::new(),
        }
    }

    /// Uploads and registers a decoded `.eepk` VFX package under `key`.
    pub fn register_package(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: VfxPackageKey,
        pkg: &VfxPackage,
    ) {
        let gpu = VfxPackageGpu::new(device, queue, &self.tex_bgl, &self.sampler, pkg);
        log::info!(
            "Uploaded VFX package {:?} ({}): {} effects, {} EMPs, {} ETRs",
            key,
            gpu.name,
            gpu.eepk.effects.len(),
            gpu.particles.len(),
            gpu.traces.len()
        );
        self.packages.insert(key, gpu);
    }

    pub fn has_package(&self, key: VfxPackageKey) -> bool {
        self.packages.contains_key(&key)
    }

    /// Clears all live effects and streaks (e.g. on stage reload or match reset).
    pub fn clear_active(&mut self) {
        self.effects.clear();
        self.speed_streaks.clear();
    }

    /// Number of currently live effect instances (for tests / debug overlays).
    pub fn active_effect_count(&self) -> usize {
        self.effects.len()
    }

    /// Spawns an effect from a loaded `.eepk` package; returns a handle for stopping it.
    pub fn play(&mut self, req: VfxSpawnRequest) -> Option<u64> {
        let pkg = self.packages.get(&req.package)?;
        let eepk_eff = pkg.eepk.effect(req.effect_id)?;

        if self.effects.len() >= MAX_ACTIVE_EFFECTS {
            self.effects.remove(0);
        }

        let offset_quat = Quat::from_euler(
            glam::EulerRot::XYZ,
            req.offset_rot.x,
            req.offset_rot.y,
            req.offset_rot.z,
        );
        let offset_matrix = Mat4::from_rotation_translation(offset_quat, req.offset_pos);

        let mut spawns = Vec::new();
        for sp in &eepk_eff.spawns {
            let s_min = if sp.scale_min > 0.0 {
                sp.scale_min
            } else {
                1.0
            };
            let s_max = if sp.scale_max >= s_min {
                sp.scale_max
            } else {
                s_min
            };
            let spawn_scale = s_min + (s_max - s_min) * self.rng.next_f32();

            let rx = lerp(sp.rot_min[0], sp.rot_max[0], self.rng.next_f32()).to_radians();
            let ry = lerp(sp.rot_min[1], sp.rot_max[1], self.rng.next_f32()).to_radians();
            let rz = lerp(sp.rot_min[2], sp.rot_max[2], self.rng.next_f32()).to_radians();
            let spawn_local = Mat4::from_rotation_translation(
                Quat::from_euler(glam::EulerRot::XYZ, rx, ry, rz),
                Vec3::from(sp.pos_offset),
            );

            let delay_remaining = sp.delay_frames.max(0) as f32;
            match sp.asset_kind {
                EepkAssetKind::Particle => {
                    let idx = sp.asset_index as usize;
                    if pkg.particles.get(idx).and_then(|o| o.as_ref()).is_some() {
                        spawns.push(ActiveSpawn::Emp(ActiveEmp {
                            asset_index: idx,
                            emitters: Vec::new(),
                            particles: Vec::new(),
                            spawn_local,
                            spawn_scale,
                            bone_name: sp.bone_name.clone(),
                            attach_type: sp.attach_type,
                            delay_remaining,
                            started: false,
                        }));
                    }
                }
                EepkAssetKind::Trace => {
                    let idx = sp.asset_index as usize;
                    if pkg.traces.get(idx).and_then(|o| o.as_ref()).is_some() {
                        spawns.push(ActiveSpawn::Etr(ActiveEtr {
                            asset_index: idx,
                            emitters: Vec::new(),
                            spawn_local,
                            spawn_scale,
                            bone_name: sp.bone_name.clone(),
                            attach_type: sp.attach_type,
                            delay_remaining,
                            started: false,
                        }));
                    }
                }
                _ => {}
            }
        }

        if spawns.is_empty() {
            return None;
        }

        let handle = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1).max(1);
        self.effects.push(ActiveEffect {
            handle,
            package: req.package,
            effect_id: req.effect_id,
            owner_fighter: req.owner_fighter,
            bone_slot: req.bone_slot,
            base_matrix: req.world_matrix,
            offset_matrix,
            scale: req.scale.max(0.01),
            stopping: false,
            spawns,
        });
        Some(handle)
    }

    /// Gracefully stops emitting new particles/trace nodes for `handle` so existing
    /// particles fade out naturally.
    pub fn stop(&mut self, handle: u64) {
        if let Some(eff) = self.effects.iter_mut().find(|e| e.handle == handle) {
            eff.stopping = true;
        }
    }

    /// Stops any live effects belonging to `owner_fighter` with matching `(package, effect_id)`.
    pub fn stop_matching(&mut self, owner_fighter: u32, package: VfxPackageKey, effect_id: u32) {
        for eff in &mut self.effects {
            if eff.owner_fighter == Some(owner_fighter)
                && eff.package == package
                && eff.effect_id == effect_id
            {
                eff.stopping = true;
            }
        }
    }

    /// Emits anime-style high-speed motion streaks around a boosting/flying fighter.
    pub fn emit_speed_lines(
        &mut self,
        center: Vec3,
        velocity_dir: Vec3,
        speed: f32,
        color: Vec4,
        count: usize,
    ) {
        let dir = velocity_dir.normalize_or_zero();
        if dir.length_squared() < 0.01 {
            return;
        }
        let up = if dir.y.abs() < 0.95 { Vec3::Y } else { Vec3::X };
        let right = dir.cross(up).normalize();
        let ortho_up = right.cross(dir).normalize();

        for _ in 0..count {
            if self.speed_streaks.len() >= 256 {
                self.speed_streaks.remove(0);
            }
            let angle = self.rng.next_f32() * std::f32::consts::TAU;
            let radius = 0.75 + self.rng.next_f32() * 2.2;
            let along = self.rng.signed_f32() * 1.4;
            let pos =
                center + (right * angle.cos() + ortho_up * angle.sin()) * radius + dir * along;
            let length = (0.9 + self.rng.next_f32() * 1.4) * (speed * 0.045).clamp(0.7, 2.4);
            let width = 0.022 + self.rng.next_f32() * 0.032;
            let life = 5.0 + self.rng.next_f32() * 6.0;
            self.speed_streaks.push(SpeedStreak {
                pos,
                dir,
                length,
                width,
                age: 0.0,
                life,
                color,
            });
        }
    }

    /// Advances all live particle and trace simulations by `dt_frames` (1.0 = one 60Hz tick).
    pub fn step(&mut self, dt_frames: f32, lookup: &dyn BoneMatrixLookup) {
        if dt_frames <= 0.0 {
            return;
        }
        let dt = dt_frames.min(4.0);

        let mut i = 0;
        while i < self.effects.len() {
            let pkg_key = self.effects[i].package;
            if !self.packages.contains_key(&pkg_key) {
                self.effects.swap_remove(i);
                continue;
            }

            // Refresh owner base transform if attached to a fighter.
            if let Some(fid) = self.effects[i].owner_fighter {
                let updated = self.effects[i]
                    .bone_slot
                    .and_then(|slot| lookup.fighter_bone_by_slot(fid, slot))
                    .or_else(|| lookup.fighter_root_matrix(fid));
                if let Some(m) = updated {
                    self.effects[i].base_matrix = m;
                }
            }

            let eff = &mut self.effects[i];
            let pkg = &self.packages[&pkg_key];
            let owner_fighter = eff.owner_fighter;
            let base_matrix = eff.base_matrix;
            let offset_matrix = eff.offset_matrix;
            let eff_scale = eff.scale;
            let stopping = eff.stopping;

            let mut any_alive = false;
            for spawn in &mut eff.spawns {
                match spawn {
                    ActiveSpawn::Emp(emp_rt) => {
                        let Some(emp_file) = pkg
                            .particles
                            .get(emp_rt.asset_index)
                            .and_then(|o| o.as_ref())
                        else {
                            continue;
                        };
                        let world = resolve_spawn_matrix(
                            owner_fighter,
                            &emp_rt.bone_name,
                            emp_rt.attach_type,
                            base_matrix,
                            offset_matrix,
                            emp_rt.spawn_local,
                            lookup,
                        );
                        step_emp(
                            emp_rt,
                            emp_file,
                            world,
                            eff_scale * emp_rt.spawn_scale,
                            dt,
                            stopping,
                            &mut self.rng,
                        );
                        let alive = !emp_rt.started
                            || !emp_rt.particles.is_empty()
                            || (!stopping && emp_rt.emitters.iter().any(|e| !e.done));
                        any_alive |= alive;
                    }
                    ActiveSpawn::Etr(etr_rt) => {
                        let Some(etr_file) =
                            pkg.traces.get(etr_rt.asset_index).and_then(|o| o.as_ref())
                        else {
                            continue;
                        };
                        let world = resolve_spawn_matrix(
                            owner_fighter,
                            &etr_rt.bone_name,
                            etr_rt.attach_type,
                            base_matrix,
                            offset_matrix,
                            etr_rt.spawn_local,
                            lookup,
                        );
                        step_etr(
                            etr_rt,
                            etr_file,
                            owner_fighter,
                            world,
                            eff_scale * etr_rt.spawn_scale,
                            dt,
                            stopping,
                            lookup,
                        );
                        let alive = !etr_rt.started
                            || etr_rt
                                .emitters
                                .iter()
                                .any(|e| !e.nodes.is_empty() || (!stopping && !e.done));
                        any_alive |= alive;
                    }
                }
            }

            if any_alive {
                i += 1;
            } else {
                self.effects.swap_remove(i);
            }
        }

        // Advance speed streaks.
        self.speed_streaks.retain_mut(|s| {
            s.age += dt;
            s.pos -= s.dir * (0.35 * dt);
            s.age < s.life
        });
    }

    /// Rebuilds dynamic VFX geometry for the current camera and uploads it to the GPU.
    pub fn prepare(&mut self, queue: &wgpu::Queue, camera_view: Mat4, camera_eye: Vec3) {
        self.cpu_vertices.clear();
        self.cpu_indices.clear();
        self.batches.clear();

        if self.effects.is_empty() && self.speed_streaks.is_empty() {
            return;
        }

        let inv_view = camera_view.inverse();
        let cam_right = inv_view.x_axis.truncate().normalize_or_zero();
        let cam_up = inv_view.y_axis.truncate().normalize_or_zero();
        let cam_fwd = inv_view.z_axis.truncate().normalize_or_zero();

        // Collect quads/strips grouped by BatchKey to keep draw calls minimal.
        let mut grouped: HashMap<BatchKey, (Vec<VfxVertex>, Vec<u32>)> = HashMap::new();

        for eff in &self.effects {
            let Some(pkg) = self.packages.get(&eff.package) else {
                continue;
            };
            for spawn in &eff.spawns {
                match spawn {
                    ActiveSpawn::Emp(emp_rt) => {
                        let Some(emp_file) = pkg
                            .particles
                            .get(emp_rt.asset_index)
                            .and_then(|o| o.as_ref())
                        else {
                            continue;
                        };
                        for p in &emp_rt.particles {
                            let Some(node) = node_at_path(&emp_file.roots, &p.node_path) else {
                                continue;
                            };
                            if (node.node_flags & emp_node_flag::HIDDEN) != 0 {
                                continue;
                            }
                            let mat = pkg.particle_material(node.material_index);
                            let tex_idx = node
                                .textures
                                .first()
                                .map(|t| t.texture_index as u16)
                                .unwrap_or(u16::MAX);
                            let key = BatchKey {
                                blend: mat.blend,
                                depth_test: mat.depth_test,
                                package: (tex_idx != u16::MAX).then_some(eff.package),
                                is_trace: false,
                                tex_index: tex_idx,
                            };
                            let (verts, idxs) = grouped.entry(key).or_default();
                            build_emp_particle_geometry(
                                p,
                                node,
                                eff.scale * emp_rt.spawn_scale,
                                mat.color_scale,
                                cam_right,
                                cam_up,
                                cam_fwd,
                                verts,
                                idxs,
                            );
                        }
                    }
                    ActiveSpawn::Etr(etr_rt) => {
                        let Some(etr_file) =
                            pkg.traces.get(etr_rt.asset_index).and_then(|o| o.as_ref())
                        else {
                            continue;
                        };
                        for em_rt in &etr_rt.emitters {
                            if em_rt.nodes.len() < 2 {
                                continue;
                            }
                            let Some(em) = etr_file.emitters.get(em_rt.emitter_index) else {
                                continue;
                            };
                            if (em.flags & etr_flag::HIDDEN) != 0 {
                                continue;
                            }
                            let mat = pkg.trace_material(em.material_index);
                            let tex_idx = em
                                .textures
                                .first()
                                .map(|t| t.texture_index as u16)
                                .unwrap_or(u16::MAX);
                            let key = BatchKey {
                                blend: mat.blend,
                                depth_test: mat.depth_test,
                                package: (tex_idx != u16::MAX).then_some(eff.package),
                                is_trace: true,
                                tex_index: tex_idx,
                            };
                            let (verts, idxs) = grouped.entry(key).or_default();
                            build_etr_ribbon_geometry(
                                em_rt,
                                em,
                                eff.scale * etr_rt.spawn_scale,
                                mat.color_scale,
                                camera_eye,
                                verts,
                                idxs,
                            );
                        }
                    }
                }
            }
        }

        // Speed-line streaks use the built-in soft glow texture with additive blending.
        if !self.speed_streaks.is_empty() {
            let key = BatchKey {
                blend: VfxBlendMode::Additive,
                depth_test: true,
                package: None,
                is_trace: false,
                tex_index: 1,
            };
            let (verts, idxs) = grouped.entry(key).or_default();
            for s in &self.speed_streaks {
                let t = (s.age / s.life).clamp(0.0, 1.0);
                let fade = (t * 4.0).min(1.0) * (1.0 - t);
                let col = Vec4::new(s.color.x, s.color.y, s.color.z, s.color.w * fade);
                let to_cam = (camera_eye - s.pos).normalize_or_zero();
                let side = s.dir.cross(to_cam).normalize_or_zero() * s.width;
                let half_len = s.dir * (s.length * 0.5);
                push_quad(
                    verts,
                    idxs,
                    s.pos - half_len - side,
                    s.pos - half_len + side,
                    s.pos + half_len + side,
                    s.pos + half_len - side,
                    [0.0, 0.0, 1.0, 1.0],
                    col,
                    col,
                );
            }
        }

        let mut keys: Vec<BatchKey> = grouped.keys().copied().collect();
        keys.sort();

        for key in keys {
            let (verts, idxs) = &grouped[&key];
            if idxs.is_empty() {
                continue;
            }
            if self.cpu_vertices.len() + verts.len() > MAX_FRAME_VERTICES
                || self.cpu_indices.len() + idxs.len() > MAX_FRAME_INDICES
            {
                break;
            }
            let base_vert = self.cpu_vertices.len() as u32;
            let first_index = self.cpu_indices.len() as u32;
            self.cpu_vertices.extend_from_slice(verts);
            self.cpu_indices
                .extend(idxs.iter().map(|&idx| idx + base_vert));
            self.batches.push(DrawBatch {
                key,
                first_index,
                index_count: idxs.len() as u32,
            });
        }

        if !self.cpu_vertices.is_empty() {
            queue.write_buffer(
                &self.vertex_buffer,
                0,
                bytemuck::cast_slice(&self.cpu_vertices),
            );
            queue.write_buffer(
                &self.index_buffer,
                0,
                bytemuck::cast_slice(&self.cpu_indices),
            );
        }
    }

    /// Draws all prepared VFX batches inside the main battle render pass.
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, camera_bg: &'a wgpu::BindGroup) {
        if self.batches.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

        let mut last_pipe: Option<usize> = None;
        for batch in &self.batches {
            let pipe_idx = batch.key.blend as usize + if batch.key.depth_test { 0 } else { 3 };
            if last_pipe != Some(pipe_idx) {
                pass.set_pipeline(&self.pipelines[pipe_idx]);
                pass.set_bind_group(0, camera_bg, &[]);
                last_pipe = Some(pipe_idx);
            }
            let tex_bg = self.resolve_texture_bg(batch.key);
            pass.set_bind_group(1, tex_bg, &[]);
            pass.draw_indexed(
                batch.first_index..batch.first_index + batch.index_count,
                0,
                0..1,
            );
        }
    }

    fn resolve_texture_bg(&self, key: BatchKey) -> &wgpu::BindGroup {
        if let Some(pkg_key) = key.package
            && let Some(pkg) = self.packages.get(&pkg_key)
        {
            let bank = if key.is_trace {
                &pkg.trace_textures
            } else {
                &pkg.particle_textures
            };
            if let Some(Some(t)) = bank.get(key.tex_index as usize) {
                return &t.bind_group;
            }
        }
        if key.tex_index == 1 {
            &self.soft_tex.bind_group
        } else {
            &self.white_tex.bind_group
        }
    }
}

// ============================================================================
// #EMP Simulation & Geometry
// ============================================================================

fn resolve_spawn_matrix(
    owner_fighter: Option<u32>,
    bone_name: &str,
    _attach_type: u8,
    base_matrix: Mat4,
    offset_matrix: Mat4,
    spawn_local: Mat4,
    lookup: &dyn BoneMatrixLookup,
) -> Mat4 {
    let anchor = if let Some(fid) = owner_fighter
        && !bone_name.is_empty()
    {
        lookup
            .fighter_bone_by_name(fid, bone_name)
            .unwrap_or(base_matrix)
    } else {
        base_matrix
    };
    anchor * offset_matrix * spawn_local
}

fn node_at_path<'a>(roots: &'a [EmpNode], path: &[usize]) -> Option<&'a EmpNode> {
    let (&first, rest) = path.split_first()?;
    let mut cur = roots.get(first)?;
    for &idx in rest {
        cur = cur.children.get(idx)?;
    }
    Some(cur)
}

fn collect_initial_emitters(
    nodes: &[EmpNode],
    prefix: &mut Vec<usize>,
    emitters: &mut Vec<EmitterRuntime>,
    rng: &mut Rng,
) {
    for (idx, node) in nodes.iter().enumerate() {
        prefix.push(idx);
        let life = (node.life.max(1) as f32
            + if node.life_random > 0 {
                rng.next_f32() * node.life_random as f32
            } else {
                0.0
            })
        .max(1.0);

        if node.is_emitter() || !node.children.is_empty() {
            emitters.push(EmitterRuntime {
                node_path: prefix.clone(),
                age: -(node.start_delay.max(0) as f32),
                life,
                emit_timer: 0.0,
                done: false,
            });
        }
        // Root visual nodes with no parent emitter spawn directly once.
        if node.is_visual() && prefix.len() == 1 {
            emitters.push(EmitterRuntime {
                node_path: prefix.clone(),
                age: -(node.start_delay.max(0) as f32),
                life,
                emit_timer: 0.0,
                done: false,
            });
        }
        if !node.is_emitter() {
            collect_initial_emitters(&node.children, prefix, emitters, rng);
        }
        prefix.pop();
    }
}

fn step_emp(
    emp_rt: &mut ActiveEmp,
    emp_file: &EmpFile,
    world: Mat4,
    scale: f32,
    dt: f32,
    stopping: bool,
    rng: &mut Rng,
) {
    if !emp_rt.started {
        emp_rt.delay_remaining -= dt;
        if emp_rt.delay_remaining > 0.0 {
            return;
        }
        emp_rt.started = true;
        let mut prefix = Vec::new();
        collect_initial_emitters(&emp_file.roots, &mut prefix, &mut emp_rt.emitters, rng);
    }

    let world_pos = world.w_axis.truncate();
    let world_rot = Mat3::from_mat4(world);

    // 1. Update emitters and spawn visual child particles.
    for em in &mut emp_rt.emitters {
        if em.done {
            continue;
        }
        let Some(node) = node_at_path(&emp_file.roots, &em.node_path) else {
            em.done = true;
            continue;
        };

        em.age += dt;
        if em.age < 0.0 {
            continue;
        }

        let looping = (node.node_flags & emp_node_flag::LOOP) != 0;
        if em.age >= em.life {
            if looping && !stopping {
                em.age %= em.life.max(1.0);
            } else {
                em.done = true;
                continue;
            }
        }

        if stopping {
            em.done = true;
            continue;
        }

        // Direct root visual node: spawn once when entering age >= 0.
        if node.is_visual() {
            if emp_rt.particles.len() < MAX_PARTICLES_PER_EMP {
                let p = spawn_visual_particle(
                    &em.node_path,
                    node,
                    world_pos,
                    Vec3::ZERO,
                    world_rot,
                    scale,
                    rng,
                );
                emp_rt.particles.push(p);
            }
            if !looping {
                em.done = true;
            } else {
                em.emit_timer = em.life;
            }
            continue;
        }

        // Emitter node: spawn its visual children according to interval/amount.
        em.emit_timer -= dt;
        if em.emit_timer <= 0.0 {
            let interval = if node.interval == 0 {
                1.0
            } else {
                node.interval as f32 + rng.next_f32() * node.interval_random as f32
            };
            em.emit_timer = interval.max(1.0);

            let count = (node.amount.max(1) as f32
                + if node.amount_random > 0 {
                    rng.next_f32() * node.amount_random as f32
                } else {
                    0.0
                })
            .round()
            .clamp(1.0, 24.0) as usize;

            let mut em_local = Vec3::from(node.position);
            let t_pct = (em.age / em.life * 100.0).clamp(0.0, 100.0);
            sample_emp_vec3(&node.animation, 0, t_pct, &mut em_local);
            let em_origin = world_pos + world_rot * (em_local * scale);

            for _ in 0..count {
                if emp_rt.particles.len() >= MAX_PARTICLES_PER_EMP {
                    break;
                }
                let (spawn_offset, spawn_vel) = sample_emitter_kinematics(node, rng);
                let p_pos = em_origin + world_rot * (spawn_offset * scale);
                let p_vel = world_rot * (spawn_vel * scale);

                for (ci, child) in node.children.iter().enumerate() {
                    if !child.is_visual() {
                        continue;
                    }
                    let mut child_path = em.node_path.clone();
                    child_path.push(ci);
                    let p = spawn_visual_particle(
                        &child_path,
                        child,
                        p_pos,
                        p_vel,
                        world_rot,
                        scale,
                        rng,
                    );
                    emp_rt.particles.push(p);
                }
            }
        }
    }

    // 2. Advance live visual particles.
    emp_rt.particles.retain_mut(|p| {
        let Some(node) = node_at_path(&emp_file.roots, &p.node_path) else {
            return false;
        };
        p.age += dt;
        let looping = (node.node_flags & emp_node_flag::LOOP) != 0 && !stopping;
        if p.age >= p.life {
            if looping {
                p.age %= p.life.max(1.0);
                p.local_pos_prev = Vec3::from(node.position);
            } else {
                return false;
            }
        }

        let t_pct = (p.age / p.life * 100.0).clamp(0.0, 100.0);
        let mut local_pos = Vec3::from(node.position);
        sample_emp_vec3(&node.animation, 0, t_pct, &mut local_pos);
        let delta_local = local_pos - p.local_pos_prev;
        p.local_pos_prev = local_pos;

        p.pos += world_rot * (delta_local * scale) + p.vel * dt;

        let mut rot_anim = Vec4::new(
            node.rotation[0],
            node.rotation[1],
            node.rotation[2],
            p.angle_speed,
        );
        sample_emp_vec4(&node.animation, 1, t_pct, &mut rot_anim);
        p.angle += rot_anim.w * dt;

        // Update flipbook / scrolling texture UVs.
        if let Some(tex) = node.textures.first() {
            update_emp_texture_uv(tex, p, dt, rng);
        }

        if node.node_type == emp_node_type::TRAIL {
            p.history.push(p.pos);
            if p.history.len() > 16 {
                p.history.remove(0);
            }
        }

        true
    });
}

fn rand_unit_dir(rng: &mut Rng) -> Vec3 {
    let z = rng.signed_f32();
    let a = rng.next_f32() * std::f32::consts::TAU;
    let r = (1.0 - z * z).max(0.0).sqrt();
    Vec3::new(r * a.cos(), z, r * a.sin())
}

fn sample_emitter_kinematics(node: &EmpNode, rng: &mut Rng) -> (Vec3, Vec3) {
    let p0 = node.emit_params[0].0 + rng.next_f32() * node.emit_params[0].1;
    let p1 = node.emit_params[1].0 + rng.next_f32() * node.emit_params[1].1;
    let p2 = node.emit_params[2].0 + rng.next_f32() * node.emit_params[2].1;

    let mut pos = Vec3::new(
        rng.signed_f32() * node.position_range[0],
        rng.signed_f32() * node.position_range[1],
        rng.signed_f32() * node.position_range[2],
    );

    let speed = p0.abs().min(2.5) * 0.15;
    let vel = match node.node_type {
        emp_node_type::EMIT_SPHERE => {
            let d = rand_unit_dir(rng);
            pos += d * p1.abs().min(3.0);
            d * speed
        }
        emp_node_type::EMIT_BOX => {
            pos += Vec3::new(
                rng.signed_f32() * p0.abs().min(3.0),
                rng.signed_f32() * p1.abs().min(3.0),
                rng.signed_f32() * p2.abs().min(3.0),
            );
            Vec3::new(0.0, speed * 0.5, 0.0)
        }
        emp_node_type::EMIT_CYLINDER | emp_node_type::EMIT_RING => {
            let a = rng.next_f32() * std::f32::consts::TAU;
            let rad = p1.abs().min(3.0);
            let dir = Vec3::new(a.cos(), 0.0, a.sin());
            pos += dir * rad;
            dir * speed + Vec3::Y * (p2 * 0.05)
        }
        _ => {
            // Point / cone emitter (0x100)
            let d = rand_unit_dir(rng);
            d * speed
        }
    };
    (pos, vel)
}

fn spawn_visual_particle(
    node_path: &[usize],
    node: &EmpNode,
    origin: Vec3,
    vel: Vec3,
    world_rot: Mat3,
    scale: f32,
    rng: &mut Rng,
) -> LiveParticle {
    let life = (node.life.max(1) as f32
        + if node.life_random > 0 {
            rng.next_f32() * node.life_random as f32
        } else {
            0.0
        })
    .max(2.0);

    let local_pos = Vec3::from(node.position);
    let rand_pos = Vec3::new(
        rng.signed_f32() * node.position_range[0],
        rng.signed_f32() * node.position_range[1],
        rng.signed_f32() * node.position_range[2],
    );
    let pos = origin + world_rot * ((local_pos + rand_pos) * scale);

    let same_mask =
        node.node_flags & (emp_node_flag::SAME_X | emp_node_flag::SAME_Y | emp_node_flag::SAME_Z);
    let r_shared = rng.next_f32();
    let size_offset = if same_mask != 0 {
        Vec3::from(node.size_range) * r_shared
    } else {
        Vec3::new(
            rng.next_f32() * node.size_range[0],
            rng.next_f32() * node.size_range[1],
            rng.next_f32() * node.size_range[2],
        )
    };

    let color_offset = Vec4::new(
        rng.next_f32() * node.color_range[0],
        rng.next_f32() * node.color_range[1],
        rng.next_f32() * node.color_range[2],
        rng.next_f32() * node.color_range[3],
    );

    let dir_sign = if (node.node_flags & emp_node_flag::BOTH_WAYS) != 0 && (rng.next_u32() & 1) != 0
    {
        -1.0
    } else {
        1.0
    };
    let angle = node.angle + rng.next_f32() * node.angle_range;
    let angle_speed = (node.angle_speed + rng.next_f32() * node.angle_speed_range) * dir_sign;

    let axis = if (node.node_flags & emp_node_flag::RANDOM_AXIS) != 0 {
        Vec3::new(rng.signed_f32(), rng.signed_f32(), rng.signed_f32()).normalize_or(Vec3::Z)
    } else {
        Vec3::from(node.axis).normalize_or(Vec3::Z)
    };

    let (uv_rect, uv_frame, mirror_x, mirror_y) = if let Some(tex) = node.textures.first() {
        let mx = tex.mirror_x == 1 || (tex.mirror_x == 2 && (rng.next_u32() & 1) != 0);
        let my = tex.mirror_y == 1 || (tex.mirror_y == 2 && (rng.next_u32() & 1) != 0);
        match &tex.mode {
            EmpTextureMode::Fixed { rect } => (*rect, 0, mx, my),
            EmpTextureMode::Scroll { .. } => ([0.0, 0.0, 1.0, 1.0], 0, mx, my),
            EmpTextureMode::Frames { frames } => {
                if frames.is_empty() {
                    ([0.0, 0.0, 1.0, 1.0], 0, mx, my)
                } else {
                    let f = if (tex.flags & 2) != 0 {
                        (rng.next_u32() as usize) % frames.len()
                    } else {
                        0
                    };
                    (frames[f].rect, f, mx, my)
                }
            }
        }
    } else {
        ([0.0, 0.0, 1.0, 1.0], 0, false, false)
    };

    LiveParticle {
        node_path: node_path.to_vec(),
        age: 0.0,
        life,
        pos,
        vel,
        local_pos_prev: local_pos,
        size_offset,
        color_offset,
        angle,
        angle_speed,
        axis,
        uv_rect,
        uv_frame,
        uv_time: 0.0,
        uv_scroll: Vec2::ZERO,
        mirror_x,
        mirror_y,
        history: if node.node_type == emp_node_type::TRAIL {
            vec![pos]
        } else {
            Vec::new()
        },
    }
}

fn update_emp_texture_uv(tex: &EmpTexture, p: &mut LiveParticle, dt: f32, rng: &mut Rng) {
    match &tex.mode {
        EmpTextureMode::Fixed { .. } => {}
        EmpTextureMode::Scroll { speed } => {
            let (mut sx, mut sy) = (speed[0] * dt, speed[1] * dt);
            if (tex.flags & 0x10) != 0 {
                std::mem::swap(&mut sx, &mut sy);
            }
            if p.mirror_x {
                sx = -sx;
            }
            if p.mirror_y {
                sy = -sy;
            }
            p.uv_scroll.x = (p.uv_scroll.x + sx).fract();
            p.uv_scroll.y = (p.uv_scroll.y + sy).fract();
        }
        EmpTextureMode::Frames { frames } => {
            if frames.is_empty() {
                return;
            }
            let cur = &frames[p.uv_frame.min(frames.len() - 1)];
            let dur = cur.duration.max(1) as f32;
            p.uv_time += dt;
            if p.uv_time >= dur {
                p.uv_time -= dur;
                if (tex.flags & 2) != 0 {
                    p.uv_frame = (rng.next_u32() as usize) % frames.len();
                } else if p.uv_frame + 1 < frames.len() {
                    p.uv_frame += 1;
                } else if (tex.flags & 1) != 0 {
                    p.uv_frame = 0;
                }
                p.uv_rect = frames[p.uv_frame].rect;
            }
        }
    }
}

fn sample_emp_vec3(anim: &toki_formats::vfx::EmpAnimation, param: u8, t_pct: f32, out: &mut Vec3) {
    for tr in &anim.tracks {
        if tr.parameter != param {
            continue;
        }
        if let Some(v) = tr.sample(t_pct) {
            match tr.component {
                0 => out.x = v,
                1 => out.y = v,
                2 => out.z = v,
                _ => {}
            }
        }
    }
}

fn sample_emp_vec4(anim: &toki_formats::vfx::EmpAnimation, param: u8, t_pct: f32, out: &mut Vec4) {
    for tr in &anim.tracks {
        if tr.parameter != param {
            continue;
        }
        if let Some(v) = tr.sample(t_pct) {
            match tr.component {
                0 => out.x = v,
                1 => out.y = v,
                2 => out.z = v,
                3 => out.w = v,
                _ => {}
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_emp_particle_geometry(
    p: &LiveParticle,
    node: &EmpNode,
    scale: f32,
    mat_color_scale: Vec4,
    cam_right: Vec3,
    cam_up: Vec3,
    _cam_fwd: Vec3,
    verts: &mut Vec<VfxVertex>,
    idxs: &mut Vec<u32>,
) {
    let t_pct = (p.age / p.life * 100.0).clamp(0.0, 100.0);

    let mut size = Vec3::from(node.size);
    sample_emp_vec3(&node.animation, 2, t_pct, &mut size);
    if (node.node_flags & emp_node_flag::SIZES) == 0 {
        size.y = size.x;
        size.z = size.x;
    }
    size = (size + p.size_offset).max(Vec3::ZERO) * scale;
    if size.x <= 0.001 && size.y <= 0.001 {
        return;
    }

    let mut c1 = Vec4::from(node.color);
    sample_emp_vec4(&node.animation, 3, t_pct, &mut c1);
    let mut c2 = if (node.node_flags & emp_node_flag::COLOR2) != 0 {
        let mut c = Vec4::from(node.color2);
        sample_emp_vec4(&node.animation, 4, t_pct, &mut c);
        c
    } else {
        c1
    };

    c1 = ((c1 + p.color_offset) * mat_color_scale).max(Vec4::ZERO);
    c2 = ((c2 + p.color_offset) * mat_color_scale).max(Vec4::ZERO);
    if c1.w <= 0.002 && c2.w <= 0.002 {
        return;
    }

    let mut u0 = p.uv_rect[0] + p.uv_scroll.x;
    let mut v0 = p.uv_rect[1] + p.uv_scroll.y;
    let mut u1 = u0 + p.uv_rect[2];
    let mut v1 = v0 + p.uv_rect[3];
    if p.mirror_x {
        std::mem::swap(&mut u0, &mut u1);
    }
    if p.mirror_y {
        std::mem::swap(&mut v0, &mut v1);
    }
    let uv = [u0, v0, u1, v1];

    let rad = p.angle.to_radians();
    let (s, c) = rad.sin_cos();

    match node.node_type {
        emp_node_type::STREAK => {
            let dir = p.vel.normalize_or(Vec3::Y);
            let side = dir.cross(cam_right.cross(cam_up)).normalize_or(cam_right);
            let half_w = side * (size.x * 0.5);
            let half_l = dir * (size.y * 0.5).max(size.x * 0.5);
            push_quad(
                verts,
                idxs,
                p.pos - half_w - half_l,
                p.pos + half_w - half_l,
                p.pos + half_w + half_l,
                p.pos - half_w + half_l,
                uv,
                c1,
                c2,
            );
        }
        emp_node_type::QUAD => {
            let up = if p.axis.y.abs() < 0.95 {
                Vec3::Y
            } else {
                Vec3::X
            };
            let r0 = p.axis.cross(up).normalize();
            let u0_vec = p.axis.cross(r0).normalize();
            let rx = (r0 * c + u0_vec * s) * (size.x * 0.5);
            let uy = (-r0 * s + u0_vec * c) * (size.y * 0.5);
            push_quad(
                verts,
                idxs,
                p.pos - rx - uy,
                p.pos + rx - uy,
                p.pos + rx + uy,
                p.pos - rx + uy,
                uv,
                c1,
                c2,
            );
        }
        emp_node_type::TRAIL => {
            if p.history.len() < 2 {
                return;
            }
            let n = p.history.len();
            for seg in 0..n - 1 {
                let a = p.history[seg];
                let b = p.history[seg + 1];
                let tangent = (b - a).normalize_or(Vec3::Y);
                let side = tangent
                    .cross(cam_right.cross(cam_up))
                    .normalize_or(cam_right);
                let t0 = seg as f32 / (n - 1) as f32;
                let t1 = (seg + 1) as f32 / (n - 1) as f32;
                let w0 = size.x * 0.5 * t0;
                let w1 = size.x * 0.5 * t1;
                let col0 = c1.lerp(c2, t0) * Vec4::new(1.0, 1.0, 1.0, t0);
                let col1 = c1.lerp(c2, t1) * Vec4::new(1.0, 1.0, 1.0, t1);
                push_quad(
                    verts,
                    idxs,
                    a - side * w0,
                    a + side * w0,
                    b + side * w1,
                    b - side * w1,
                    [uv[0], lerp(uv[1], uv[3], t0), uv[2], lerp(uv[1], uv[3], t1)],
                    col0,
                    col1,
                );
            }
        }
        emp_node_type::CONE => {
            let segs = (node.segment_count.clamp(6, 24)) as usize;
            let r_bot = size.x.max(0.05);
            let r_top = size.z.max(size.x * 0.35);
            let height = size.y.max(0.05);
            for k in 0..segs {
                let a0 = (k as f32 / segs as f32) * std::f32::consts::TAU + rad;
                let a1 = ((k + 1) as f32 / segs as f32) * std::f32::consts::TAU + rad;
                let d0 = Vec3::new(a0.cos(), 0.0, a0.sin());
                let d1 = Vec3::new(a1.cos(), 0.0, a1.sin());
                let p0 = p.pos + d0 * r_bot;
                let p1 = p.pos + d1 * r_bot;
                let p2 = p.pos + d1 * r_top + Vec3::Y * height;
                let p3 = p.pos + d0 * r_top + Vec3::Y * height;
                let tu0 = lerp(uv[0], uv[2], k as f32 / segs as f32);
                let tu1 = lerp(uv[0], uv[2], (k + 1) as f32 / segs as f32);
                push_quad(
                    verts,
                    idxs,
                    p0,
                    p1,
                    p2,
                    p3,
                    [tu0, uv[1], tu1, uv[3]],
                    c1,
                    c2,
                );
            }
        }
        _ => {
            // 0x200 Billboard (and 0x204 fallback)
            let rx = (cam_right * c + cam_up * s) * (size.x * 0.5);
            let uy = (-cam_right * s + cam_up * c) * (size.y * 0.5);
            push_quad(
                verts,
                idxs,
                p.pos - rx - uy,
                p.pos + rx - uy,
                p.pos + rx + uy,
                p.pos - rx + uy,
                uv,
                c1,
                c2,
            );
        }
    }
}

// ============================================================================
// #ETR Trace / Ribbon Simulation & Geometry
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn step_etr(
    etr_rt: &mut ActiveEtr,
    etr_file: &EtrFile,
    owner_fighter: Option<u32>,
    fallback_world: Mat4,
    scale: f32,
    dt: f32,
    stopping: bool,
    lookup: &dyn BoneMatrixLookup,
) {
    if !etr_rt.started {
        etr_rt.delay_remaining -= dt;
        if etr_rt.delay_remaining > 0.0 {
            return;
        }
        etr_rt.started = true;
        for (idx, em) in etr_file.emitters.iter().enumerate() {
            etr_rt.emitters.push(TraceEmitterRuntime {
                emitter_index: idx,
                age: -(em.start.max(0) as f32),
                spawn_accum: 0.0,
                last_pos: None,
                uv_scroll: Vec2::ZERO,
                nodes: Vec::new(),
                done: false,
            });
        }
    }

    for rt in &mut etr_rt.emitters {
        let Some(em) = etr_file.emitters.get(rt.emitter_index) else {
            rt.done = true;
            continue;
        };

        rt.age += dt;
        if rt.age < 0.0 {
            continue;
        }

        // Scroll UVs.
        if let Some(tex) = em.textures.first()
            && let EtrTextureMode::Scroll { speed } = tex.mode
        {
            rt.uv_scroll.x = (rt.uv_scroll.x + speed[0] * dt).fract();
            rt.uv_scroll.y = (rt.uv_scroll.y + speed[1] * dt).fract();
        }

        // Age existing ribbon nodes.
        rt.nodes.retain_mut(|n| {
            n.age += dt;
            n.age < n.life
        });

        let expired = em.duration >= 0 && rt.age >= em.duration as f32;
        if stopping || expired {
            rt.done = true;
            continue;
        }

        // Resolve emitter anchor bone.
        let bone_mat = owner_fighter
            .and_then(|fid| {
                if !em.node_name.is_empty() {
                    lookup.fighter_bone_by_name(fid, &em.node_name)
                } else {
                    None
                }
            })
            .unwrap_or(fallback_world);
        let local_rot = Quat::from_euler(
            glam::EulerRot::XYZ,
            em.rotation[0],
            em.rotation[1],
            em.rotation[2],
        );
        let em_mat =
            bone_mat * Mat4::from_rotation_translation(local_rot, Vec3::from(em.position) * scale);
        let pos = em_mat.w_axis.truncate();
        let right = em_mat.x_axis.truncate().normalize_or(Vec3::X);

        let should_spawn = if (em.flags & etr_flag::SPAWN_BY_DISTANCE) != 0 {
            let min_dist = 0.15f32;
            rt.last_pos.is_none_or(|p| p.distance(pos) >= min_dist)
        } else {
            let interval = (em.interval.max(1)) as f32;
            rt.spawn_accum -= dt;
            if rt.spawn_accum <= 0.0 {
                rt.spawn_accum = interval;
                true
            } else {
                false
            }
        };

        if should_spawn {
            rt.last_pos = Some(pos);
            let life = em.life.max(4) as f32;
            rt.nodes.insert(
                0,
                TraceNode {
                    pos,
                    right,
                    age: 0.0,
                    life,
                },
            );
            if rt.nodes.len() > MAX_TRACE_NODES {
                rt.nodes.pop();
            }
        }
    }
}

fn build_etr_ribbon_geometry(
    rt: &TraceEmitterRuntime,
    em: &EtrEmitter,
    scale: f32,
    mat_color_scale: Vec4,
    camera_eye: Vec3,
    verts: &mut Vec<VfxVertex>,
    idxs: &mut Vec<u32>,
) {
    let n = rt.nodes.len();
    if n < 2 {
        return;
    }

    let c0_base = Vec4::from(em.colors[0]) * mat_color_scale;
    let c1_base = if (em.flags & etr_flag::SHARED_COLOR) != 0 {
        c0_base
    } else {
        Vec4::from(em.colors[1]) * mat_color_scale
    };
    let half_w = (em.width.abs().max(0.05) * 0.5) * scale;
    let cam_facing = (em.flags & etr_flag::CAMERA_FACING) != 0;

    let uv_rect = match em.textures.first().map(|t| &t.mode) {
        Some(EtrTextureMode::Fixed { rect }) => *rect,
        Some(EtrTextureMode::Sequence { keys, .. }) => {
            keys.first().map(|k| k.rect).unwrap_or([0.0, 0.0, 1.0, 1.0])
        }
        _ => [0.0, 0.0, 1.0, 1.0],
    };

    for i in 0..n - 1 {
        let a = &rt.nodes[i];
        let b = &rt.nodes[i + 1];
        let ta = (a.age / a.life).clamp(0.0, 1.0);
        let tb = (b.age / b.life).clamp(0.0, 1.0);
        let fade_a = 1.0 - ta;
        let fade_b = 1.0 - tb;

        let tangent = (a.pos - b.pos).normalize_or(Vec3::Z);
        let side_a = if cam_facing {
            tangent
                .cross((camera_eye - a.pos).normalize_or(Vec3::Y))
                .normalize_or(a.right)
        } else {
            a.right
        };
        let side_b = if cam_facing {
            tangent
                .cross((camera_eye - b.pos).normalize_or(Vec3::Y))
                .normalize_or(b.right)
        } else {
            b.right
        };

        let wa = half_w * (0.25 + 0.75 * fade_a);
        let wb = half_w * (0.25 + 0.75 * fade_b);

        let v0 = uv_rect[1] + rt.uv_scroll.y + (i as f32 / (n - 1) as f32) * uv_rect[3];
        let v1 = uv_rect[1] + rt.uv_scroll.y + ((i + 1) as f32 / (n - 1) as f32) * uv_rect[3];
        let u0 = uv_rect[0] + rt.uv_scroll.x;
        let u1 = u0 + uv_rect[2];

        let col_a0 = Vec4::new(c0_base.x, c0_base.y, c0_base.z, c0_base.w * fade_a);
        let col_a1 = Vec4::new(c1_base.x, c1_base.y, c1_base.z, c1_base.w * fade_a);
        let col_b0 = Vec4::new(c0_base.x, c0_base.y, c0_base.z, c0_base.w * fade_b);
        let col_b1 = Vec4::new(c1_base.x, c1_base.y, c1_base.z, c1_base.w * fade_b);

        let base = verts.len() as u32;
        verts.push(VfxVertex {
            position: (a.pos - side_a * wa).to_array(),
            uv: [u0, v0],
            color: col_a0.to_array(),
        });
        verts.push(VfxVertex {
            position: (a.pos + side_a * wa).to_array(),
            uv: [u1, v0],
            color: col_a1.to_array(),
        });
        verts.push(VfxVertex {
            position: (b.pos + side_b * wb).to_array(),
            uv: [u1, v1],
            color: col_b1.to_array(),
        });
        verts.push(VfxVertex {
            position: (b.pos - side_b * wb).to_array(),
            uv: [u0, v1],
            color: col_b0.to_array(),
        });
        idxs.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    verts: &mut Vec<VfxVertex>,
    idxs: &mut Vec<u32>,
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
    p3: Vec3,
    uv: [f32; 4],
    c_bot: Vec4,
    c_top: Vec4,
) {
    let base = verts.len() as u32;
    verts.push(VfxVertex {
        position: p0.to_array(),
        uv: [uv[0], uv[3]],
        color: c_bot.to_array(),
    });
    verts.push(VfxVertex {
        position: p1.to_array(),
        uv: [uv[2], uv[3]],
        color: c_bot.to_array(),
    });
    verts.push(VfxVertex {
        position: p2.to_array(),
        uv: [uv[2], uv[1]],
        color: c_top.to_array(),
    });
    verts.push(VfxVertex {
        position: p3.to_array(),
        uv: [uv[0], uv[1]],
        color: c_top.to_array(),
    });
    idxs.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn upload_vfx_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    img: &RgbaImage,
) -> UploadedTexture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vfx-texture"),
        size: wgpu::Extent3d {
            width: img.width.max(1),
            height: img.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: img.mips.len().max(1) as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    write_mips(queue, &texture, 0, img);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("vfx-tex-bg"),
        layout: tex_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    UploadedTexture {
        _texture: texture,
        bind_group,
    }
}
