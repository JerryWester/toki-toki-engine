//! GPU resources and pose evaluation for skinned Xenoverse 2 character models.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use toki_formats::chara::{CharaAsset, CharaTexture};
use toki_formats::dds::RgbaImage;
use toki_formats::ean::{
    AnimLayerBlender, AnimationSequencer, Ean, EanComposition, apply_pose_to_skeleton,
};
use toki_formats::esk::Esk;
use std::collections::HashMap;
use std::sync::Arc;

use wgpu::util::DeviceExt;

use crate::game_shader::{
    FrameConstants, GameShaderCache, GameTechnique, TextureRole, fill_cbuffer, is_material_cbuffer,
    texture_role,
};
use toki_formats::dxbc::wgsl::ResourceKind;
use toki_formats::emb::EmmMaterial;

pub const MAX_BONES: usize = 192;

const FLAG_EYE: u32 = 1;
const FLAG_HAS_DYT: u32 = 2;
const FLAG_HAS_DATA: u32 = 4;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GpuSkinnedVertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    bone_indices: [u32; 4],
    bone_weights: [f32; 4],
}

impl GpuSkinnedVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Uint32x4,
        4 => Float32x4,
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
struct PoseUniform {
    model: [[f32; 4]; 4],
    bones: [[[f32; 4]; 4]; MAX_BONES],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GpuCharaMaterial {
    /// x: DYT band (`MatScale1X`), y: `SpcCoeff`, z: `SpcPower`.
    params: [f32; 4],
    /// x: `RimCoeff`, y: `RimPower`.
    rim: [f32; 4],
    /// `MatDifR/G/B`.
    mat_dif: [f32; 4],
    /// `MatSpcR/G/B`.
    mat_spc: [f32; 4],
    flags: [u32; 4],
}

/// Bytes per vertex in the character vertex buffer (game shaders read it too).
pub const SKINNED_VERTEX_SIZE: usize = std::mem::size_of::<GpuSkinnedVertex>();

#[cfg(test)]
pub(crate) const GPU_CHARA_MATERIAL_SIZE: usize = std::mem::size_of::<GpuCharaMaterial>();

struct CharaDrawCall {
    bind_group: wgpu::BindGroup,
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
    alpha_blend: bool,
    /// Set when the material's technique runs with the game's own shader.
    game: Option<GameDraw>,
}

/// A draw that uses a translated game technique.
struct GameDraw {
    technique: Arc<GameTechnique>,
    bind_group: wgpu::BindGroup,
    emm: Option<EmmMaterial>,
    /// Material-dependent constant buffers: `(binding index, buffer)`.
    own_buffers: Vec<(usize, wgpu::Buffer)>,
}

/// Constant buffers shared by all game-shader draws of one character, keyed
/// by reflected name and size (the same name has the same layout).
struct SharedCbuffer {
    technique: Arc<GameTechnique>,
    binding: usize,
    buffer: wgpu::Buffer,
}

/// Shared WebGPU pipelines and bind group layouts for all skinned characters.
pub struct CharaPipeline {
    pipeline: wgpu::RenderPipeline,
    pose_bgl: wgpu::BindGroupLayout,
    material_bgl: wgpu::BindGroupLayout,
    data_sampler: wgpu::Sampler,
    dyt_sampler: wgpu::Sampler,
}

impl CharaPipeline {
    pub fn new(
        device: &wgpu::Device,
        camera_bgl: &wgpu::BindGroupLayout,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        let pose_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("chara-pose-bgl"),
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

        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("chara-material-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex_entry(1),
                tex_entry(2),
                samp_entry(3),
                samp_entry(4),
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("chara-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/chara.wgsl").into()),
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("chara-pipeline-layout"),
            bind_group_layouts: &[Some(camera_bgl), Some(&pose_bgl), Some(&material_bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("chara-skinned-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(GpuSkinnedVertex::layout())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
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
                format: depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let data_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("chara-data-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let dyt_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("chara-dyt-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            pose_bgl,
            material_bgl,
            data_sampler,
            dyt_sampler,
        }
    }
}

/// One uploaded skinned character with its own skeleton, full `#EAN` animation bank,
/// `AnimationSequencer`, cross-fade blender, and GPU pose buffer.
pub struct CharaGpu {
    skeleton: Esk,
    inv_bind: Vec<Mat4>,
    ean: Option<Ean>,
    sequencer: Option<AnimationSequencer>,
    /// `CMN.ean` (BAC EAN type 0) and its own player.
    cmn_ean: Option<Ean>,
    cmn_sequencer: Option<AnimationSequencer>,
    /// The bank the last [`Self::play_action_clip`] picked: 0 = `CMN.ean`,
    /// 5 = the character's `.ean`.
    active_bank: i16,
    /// The clip the sim's action asked for, and its BAC `MOVE_*` flags.
    action_clip: Option<(i16, usize)>,
    pin_axes: u32,
    blender: AnimLayerBlender,
    pose_buffer: wgpu::Buffer,
    pose_bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    draws: Vec<CharaDrawCall>,
    shared_cbuffers: Vec<SharedCbuffer>,
    model: Mat4,
    skin: Vec<Mat4>,
    _textures: Vec<wgpu::Texture>,
    _buffers: Vec<wgpu::Buffer>,
}

impl CharaGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &CharaPipeline,
        asset: &CharaAsset,
        mut game_shaders: Option<&mut GameShaderCache>,
    ) -> Self {
        let identity = Mat4::IDENTITY.to_cols_array_2d();
        let initial_pose = PoseUniform {
            model: identity,
            bones: [identity; MAX_BONES],
        };
        let pose_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chara-pose-buffer"),
            contents: bytemuck::bytes_of(&initial_pose),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let pose_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("chara-pose-bg"),
            layout: &shared.pose_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: pose_buffer.as_entire_binding(),
            }],
        });

        let mut textures: Vec<wgpu::Texture> = asset
            .textures
            .iter()
            .map(|t| upload_chara_texture(device, queue, t))
            .collect();
        // Fallback neutral linear DATA texture (zero ink/shadow) + white sRGB DYT fallback.
        let neutral_data = upload_chara_texture(
            device,
            queue,
            &CharaTexture {
                image: RgbaImage {
                    width: 1,
                    height: 1,
                    mips: vec![vec![0, 0, 0, 128]],
                },
                srgb: false,
            },
        );
        textures.push(neutral_data);
        let neutral_data_idx = textures.len() - 1;

        let white_dyt = upload_chara_texture(
            device,
            queue,
            &CharaTexture {
                image: RgbaImage {
                    width: 1,
                    height: 1,
                    mips: vec![vec![255, 255, 255, 255]],
                },
                srgb: true,
            },
        );
        textures.push(white_dyt);
        let white_dyt_idx = textures.len() - 1;

        let black = upload_chara_texture(
            device,
            queue,
            &CharaTexture {
                image: RgbaImage {
                    width: 1,
                    height: 1,
                    mips: vec![vec![0, 0, 0, 255]],
                },
                srgb: false,
            },
        );
        textures.push(black);
        let black_idx = textures.len() - 1;

        let views: Vec<wgpu::TextureView> = textures
            .iter()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
            .collect();
        // The game's shaders read colour textures without sRGB decoding.
        let raw_views: Vec<wgpu::TextureView> = textures
            .iter()
            .map(|t| {
                t.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(t.format().remove_srgb_suffix()),
                    ..Default::default()
                })
            })
            .collect();
        let mut shared_cbuffers: Vec<SharedCbuffer> = Vec::new();
        let mut shared_by_name: HashMap<(String, u32), usize> = HashMap::new();

        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut draws = Vec::with_capacity(asset.draws.len());
        let mut buffers = Vec::with_capacity(asset.draws.len());

        for d in &asset.draws {
            let base_vertex = vertices.len() as i32;
            let first_index = indices.len() as u32;
            vertices.extend(d.vertices.iter().map(|v| GpuSkinnedVertex {
                position: v.position,
                normal: v.normal,
                uv: v.uv,
                bone_indices: v.bone_indices.map(|i| i.min((MAX_BONES - 1) as u32)),
                bone_weights: v.bone_weights,
            }));
            indices.extend_from_slice(&d.indices);

            let m = &d.material;
            let lit = &m.lighting;
            let mut flags = 0u32;
            if m.is_eye {
                flags |= FLAG_EYE;
            }
            if m.dyt_tex.is_some() {
                flags |= FLAG_HAS_DYT;
            }
            if m.data_tex.is_some() {
                flags |= FLAG_HAS_DATA;
            }

            let mat_uniform = GpuCharaMaterial {
                params: [m.dyt_band, lit.spc_coeff, lit.spc_power, 0.0],
                rim: [lit.rim_coeff, lit.rim_power, 0.0, 0.0],
                mat_dif: [lit.mat_dif[0], lit.mat_dif[1], lit.mat_dif[2], 1.0],
                mat_spc: [lit.mat_spc[0], lit.mat_spc[1], lit.mat_spc[2], 1.0],
                flags: [flags, 0, 0, 0],
            };
            let mat_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("chara-mat-uniform"),
                contents: bytemuck::bytes_of(&mat_uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let data_view = &views[m.data_tex.unwrap_or(neutral_data_idx)];
            let dyt_view = &views[m.dyt_tex.unwrap_or(white_dyt_idx)];
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("chara-mat-bg"),
                layout: &shared.material_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: mat_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(data_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(dyt_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&shared.data_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&shared.dyt_sampler),
                    },
                ],
            });
            buffers.push(mat_buf);

            let game = d
                .emm
                .as_ref()
                .filter(|e| !e.shader.is_empty())
                .and_then(|e| game_shaders.as_deref_mut()?.technique(device, &e.shader))
                .map(|technique| {
                    let data_view = &raw_views[m.data_tex.unwrap_or(neutral_data_idx)];
                    let dyt_view = &raw_views[m.dyt_tex.unwrap_or(white_dyt_idx)];
                    let white_view = &raw_views[white_dyt_idx];
                    let black_view = &raw_views[black_idx];
                    build_game_draw(
                        device,
                        shared,
                        technique,
                        d.emm.clone(),
                        [data_view, dyt_view, white_view, black_view],
                        &mut shared_cbuffers,
                        &mut shared_by_name,
                    )
                });

            draws.push(CharaDrawCall {
                bind_group,
                first_index,
                index_count: d.indices.len() as u32,
                base_vertex,
                alpha_blend: m.alpha_blend,
                game,
            });
        }

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chara-vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("chara-indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let ean = asset.ean.clone();
        let sequencer = ean.as_ref().map(|bank| {
            let mut seq = AnimationSequencer::new(bank);
            seq.looped = true;
            seq.set_id(bank, 0);
            seq
        });
        let cmn_ean = asset.cmn_ean.clone();
        let cmn_sequencer = cmn_ean.as_ref().map(AnimationSequencer::new);
        let blender = AnimLayerBlender::new(&asset.skeleton);

        log::info!(
            "Uploaded character {}_{:03}: {} bones, {} draws, {} tris, ean_clips={}, idle={:?}",
            asset.code,
            asset.costume,
            asset.skeleton.bones.len(),
            draws.len(),
            indices.len() / 3,
            ean.as_ref().map(|e| e.non_empty_count()).unwrap_or(0),
            asset.idle_clip().map(|c| c.name.as_str())
        );

        Self {
            skeleton: asset.skeleton.clone(),
            inv_bind: asset.inv_bind.clone(),
            ean,
            sequencer,
            cmn_ean,
            cmn_sequencer,
            active_bank: 5,
            action_clip: None,
            pin_axes: 0,
            blender,
            pose_buffer,
            pose_bind_group,
            vertex_buffer,
            index_buffer,
            draws,
            shared_cbuffers,
            model: Mat4::IDENTITY,
            skin: Vec::new(),
            _textures: textures,
            _buffers: buffers,
        }
    }

    /// How many draws run with the game's own shaders.
    pub fn game_shader_draws(&self) -> usize {
        self.draws.iter().filter(|d| d.game.is_some()).count()
    }

    /// Refills the game shaders' constant buffers for this frame (after
    /// [`Self::update_pose`]).
    #[allow(clippy::too_many_arguments)]
    pub fn update_game_constants(
        &self,
        queue: &wgpu::Queue,
        view: Mat4,
        projection: Mat4,
        eye: glam::Vec3,
        lighting: &crate::lighting::SceneLighting,
        screen: (u32, u32),
        overrides: &[(String, Vec<f32>)],
    ) {
        if self.shared_cbuffers.is_empty() && self.draws.iter().all(|d| d.game.is_none()) {
            return;
        }
        let center = self.model.transform_point3(glam::Vec3::Y);
        let frame = FrameConstants {
            view,
            projection,
            model: self.model,
            eye,
            lighting,
            light_position: center + lighting.light_vector() * 1000.0,
            screen,
            skin: &self.skin,
            overrides,
        };
        for s in &self.shared_cbuffers {
            write_cbuffer(queue, &s.technique, s.binding, &s.buffer, &frame, None);
        }
        for d in &self.draws {
            if let Some(g) = &d.game {
                for (binding, buffer) in &g.own_buffers {
                    write_cbuffer(queue, &g.technique, *binding, buffer, &frame, g.emm.as_ref());
                }
            }
        }
    }

    /// Switches the active `#EAN` clip with an optional cross-fade duration in seconds.
    pub fn play_clip(&mut self, clip_id: usize, looped: bool, mirrored: bool, blend_sec: f32) {
        if let (Some(ean), Some(seq)) = (&self.ean, &mut self.sequencer) {
            self.blender.start_transition(blend_sec);
            seq.looped = looped;
            seq.mirrored = mirrored;
            seq.set_id(ean, clip_id);
        }
    }

    /// Plays the clip a BAC animation item names: `ean_type` 0 is
    /// `CMN.ean`, 5 the character's own. The sim drives the frame (see
    /// [`Self::update_pose`]), so the clip never loops on its own. Changing
    /// clips cross-fades over `blend_sec`. `move_flags` are the item's BAC
    /// `MOVE_*` bits (0x1/0x2/0x4): the sim already moves the body along
    /// them, so the pose keeps `b_C_Base` at its bind position on those
    /// axes. Returns false when that bank or clip is not loaded.
    pub fn play_action_clip(
        &mut self,
        ean_type: i16,
        clip_id: usize,
        move_flags: u32,
        blend_sec: f32,
    ) -> bool {
        let (ean, seq) = match ean_type {
            0 => (&self.cmn_ean, &mut self.cmn_sequencer),
            5 => (&self.ean, &mut self.sequencer),
            _ => return false,
        };
        let (Some(ean), Some(seq)) = (ean, seq) else {
            return false;
        };
        if ean.clip(clip_id).is_none() {
            return false;
        }
        self.pin_axes = move_flags & 0x7;
        if self.action_clip == Some((ean_type, clip_id)) {
            return true;
        }
        if self.action_clip.is_some() {
            self.blender.start_transition(blend_sec);
        }
        self.action_clip = Some((ean_type, clip_id));
        self.active_bank = ean_type;
        seq.looped = false;
        seq.mirrored = false;
        seq.set_id(ean, clip_id);
        true
    }

    /// Evaluates the active animation pose at `frame` via `AnimationSequencer` +
    /// `SkeletonAnimator::Visit` and uploads its world & bone skinning matrices.
    pub fn update_pose(&mut self, queue: &wgpu::Queue, model: Mat4, frame: f32) {
        let (ean, seq) = if self.active_bank == 0 {
            (&self.cmn_ean, &mut self.cmn_sequencer)
        } else {
            (&self.ean, &mut self.sequencer)
        };
        let skin = if let (Some(ean), Some(seq)) = (ean, seq) {
            seq.set_frame(frame);
            if seq.calculate(ean) {
                if self.pin_axes != 0
                    && let (Some(ni), Some(bone)) = (
                        seq.pose.find_node("b_C_Base"),
                        self.skeleton
                            .bones
                            .iter()
                            .find(|b| b.name.eq_ignore_ascii_case("b_C_Base")),
                    )
                {
                    let p = &mut seq.pose.transforms[ni].position;
                    let bind = bone.relative.position;
                    for (axis, (v, b)) in p.iter_mut().zip(bind).take(3).enumerate() {
                        if self.pin_axes & (1 << axis) != 0 {
                            *v = b;
                        }
                    }
                }
                let blended = self.blender.evaluate(&seq.pose, 1.0 / 60.0);
                apply_pose_to_skeleton(
                    &self.skeleton,
                    &self.inv_bind,
                    blended,
                    EanComposition::Direct,
                )
            } else {
                vec![Mat4::IDENTITY; self.skeleton.bones.len()]
            }
        } else {
            vec![Mat4::IDENTITY; self.skeleton.bones.len()]
        };
        let identity = Mat4::IDENTITY.to_cols_array_2d();
        let mut pose = PoseUniform {
            model: model.to_cols_array_2d(),
            bones: [identity; MAX_BONES],
        };
        for (dst, src) in pose.bones.iter_mut().zip(skin.iter()) {
            *dst = src.to_cols_array_2d();
        }
        queue.write_buffer(&self.pose_buffer, 0, bytemuck::bytes_of(&pose));
        self.model = model;
        self.skin = skin;
    }

    pub fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shared: &'a CharaPipeline,
        camera_bg: &'a wgpu::BindGroup,
    ) {
        pass.set_pipeline(&shared.pipeline);
        pass.set_bind_group(0, camera_bg, &[]);
        pass.set_bind_group(1, &self.pose_bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut engine_pipeline_set = true;
        for d in &self.draws {
            let range = d.first_index..d.first_index + d.index_count;
            if let Some(g) = &d.game {
                pass.set_pipeline(g.technique.pipeline(d.alpha_blend));
                pass.set_bind_group(0, &g.bind_group, &[]);
                pass.draw_indexed(range, d.base_vertex, 0..1);
                engine_pipeline_set = false;
                continue;
            }
            if !engine_pipeline_set {
                pass.set_pipeline(&shared.pipeline);
                pass.set_bind_group(0, camera_bg, &[]);
                pass.set_bind_group(1, &self.pose_bind_group, &[]);
                engine_pipeline_set = true;
            }
            pass.set_bind_group(2, &d.bind_group, &[]);
            pass.draw_indexed(range, d.base_vertex, 0..1);
        }
    }
}

fn write_cbuffer(
    queue: &wgpu::Queue,
    technique: &GameTechnique,
    binding: usize,
    buffer: &wgpu::Buffer,
    frame: &FrameConstants,
    emm: Option<&EmmMaterial>,
) {
    let b = &technique.bindings()[binding];
    let (Some(cb), ResourceKind::Uniform { size }) = (technique.cbuffer(b), &b.kind) else {
        return;
    };
    queue.write_buffer(buffer, 0, &fill_cbuffer(cb, *size as usize, frame, emm));
}

/// Creates the bind group (and material constant buffers) of one game-shader draw.
fn build_game_draw(
    device: &wgpu::Device,
    shared: &CharaPipeline,
    technique: Arc<GameTechnique>,
    emm: Option<EmmMaterial>,
    [data_view, toon_view, white_view, black_view]: [&wgpu::TextureView; 4],
    shared_cbuffers: &mut Vec<SharedCbuffer>,
    shared_by_name: &mut HashMap<(String, u32), usize>,
) -> GameDraw {
    let mut own_buffers: Vec<(usize, wgpu::Buffer)> = Vec::new();
    // Buffers first, so the entries below can borrow them.
    let mut buffer_for: Vec<Option<(bool, usize)>> = Vec::new();
    for (i, b) in technique.bindings().iter().enumerate() {
        let ResourceKind::Uniform { size } = b.kind else {
            buffer_for.push(None);
            continue;
        };
        let new_buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("game-shader-cbuffer"),
                size: u64::from(size),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        match technique.cbuffer(b) {
            Some(cb) if !is_material_cbuffer(cb) => {
                let key = (cb.name.clone(), size);
                let idx = *shared_by_name.entry(key).or_insert_with(|| {
                    shared_cbuffers.push(SharedCbuffer {
                        technique: technique.clone(),
                        binding: i,
                        buffer: new_buffer(),
                    });
                    shared_cbuffers.len() - 1
                });
                buffer_for.push(Some((true, idx)));
            }
            _ => {
                own_buffers.push((i, new_buffer()));
                buffer_for.push(Some((false, own_buffers.len() - 1)));
            }
        }
    }

    let entries: Vec<wgpu::BindGroupEntry> = technique
        .bindings()
        .iter()
        .enumerate()
        .map(|(i, b)| wgpu::BindGroupEntry {
            binding: b.binding,
            resource: match &b.kind {
                ResourceKind::Uniform { .. } => match buffer_for[i] {
                    Some((true, idx)) => shared_cbuffers[idx].buffer.as_entire_binding(),
                    Some((false, idx)) => own_buffers[idx].1.as_entire_binding(),
                    None => unreachable!(),
                },
                ResourceKind::Texture { .. } => wgpu::BindingResource::TextureView(
                    match texture_role(b.name.as_deref(), b.register) {
                        TextureRole::Data => data_view,
                        TextureRole::Toon => toon_view,
                        TextureRole::White => white_view,
                        TextureRole::Black => black_view,
                    },
                ),
                ResourceKind::Sampler { .. } => wgpu::BindingResource::Sampler(
                    match texture_role(b.name.as_deref(), b.register) {
                        TextureRole::Toon => &shared.dyt_sampler,
                        _ => &shared.data_sampler,
                    },
                ),
            },
        })
        .collect();
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("game-shader-bg"),
        layout: technique.bind_group_layout(),
        entries: &entries,
    });
    GameDraw {
        technique,
        bind_group,
        emm,
        own_buffers,
    }
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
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

fn samp_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn upload_chara_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &CharaTexture,
) -> wgpu::Texture {
    let img = &tex.image;
    let format = if tex.srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("chara-texture"),
        size: wgpu::Extent3d {
            width: img.width.max(1),
            height: img.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: img.mips.len().max(1) as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        // Game shaders view colour textures without sRGB decoding.
        view_formats: if tex.srgb { &[wgpu::TextureFormat::Rgba8Unorm] } else { &[] },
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
