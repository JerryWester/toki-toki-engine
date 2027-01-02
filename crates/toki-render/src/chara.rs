//! GPU resources and pose evaluation for skinned Xenoverse 2 character models.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3, Vec4};
use toki_formats::avatar::form_toon_table;
use toki_formats::chara::CharaAsset;
use toki_formats::dds::DdsImage;
use toki_formats::ean::{
    AnimLayerBlender, AnimationPose, AnimationSequencer, Ean, EanComposition, PoseLayer,
    apply_pose_to_skeleton,
};
use toki_formats::emd::TextureAddress;
use toki_formats::esk::Esk;
use toki_formats::event_motions::POSES_TYPE;
use toki_formats::skill::{SkillAsset, SkillChanges};
use toki_sim::mob_action::anim_flags::pinned_axes;
use toki_sim::mob_action::{LayerPose, skill_bank_slot};
use wgpu::util::DeviceExt;

use crate::game_shader::{
    Blend, DrawMaterial, FadeColors, FrameConstants, GameDraw, GameShaderCache, GlareTarget,
    MaterialAnimOverrides, MaterialState, SceneTextures, SharedCbuffers, TextureRole, VertexSource,
    texture_role,
};
use crate::texture;

pub const MAX_BONES: usize = 192;

/// What of the game's shaders a character is drawn with.
pub(crate) fn shader_draws(
    asset: &CharaAsset,
) -> impl Iterator<Item = (&str, VertexSource, MaterialState)> {
    let materials = asset.draws.iter().filter_map(|d| d.emm.as_ref());
    materials.filter(|m| !m.shader.is_empty()).map(|m| {
        let state = MaterialState {
            fighter: true,
            ..MaterialState::on(VertexSource::Skinned, Some(m))
        };
        (m.shader.as_str(), VertexSource::Skinned, state)
    })
}

use crate::camera::{SceneTargets, SceneView};
use crate::lighting::{CharaDynToonLight, KeyLight};
use crate::secondary::Secondary;
use crate::shadow::ShadowMap;
use crate::stage::address_mode;
use crate::sub_buffer::CharaSubBufferParams;

/// The bone a clip carries the body with, and the one the body tilts about.
const ROOT_BONE: &str = "b_C_Base";
const PELVIS_BONE: &str = "b_C_Pelvis";
const CHEST_BONE: &str = "b_C_Chest";
/// The first bone of a tail.
const TAIL_BONE: &str = "X_T_TAIL1";
/// The bones of the left and the right pupil, which move its picture, and the
/// materials with these pictures (`Chara::UpdateEyes`, 0x14028b290).
const IRIS_BONES: [&str; 2] = ["f_L_EyeIris", "f_R_EyeIris"];
const EYE_MATERIALS: [[&str; 4]; 2] = [
    ["eye_l", "eye_l_sub", "eye_L_SS", "eye_L_SS3"],
    ["eye_r", "eye_r_sub", "eye_R_SS", "eye_R_SS3"],
];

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
    casts_shadow: bool,
    /// Set when the material's technique runs with the game's own shader.
    game: Option<GameDraw>,
}

/// Shared WebGPU pipelines and bind group layouts for all skinned characters.
pub struct CharaPipeline {
    pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow: ShadowMap,
    pose_bgl: wgpu::BindGroupLayout,
    material_bgl: wgpu::BindGroupLayout,
    data_sampler: wgpu::Sampler,
    dyt_sampler: wgpu::Sampler,
}

impl CharaPipeline {
    pub fn new(device: &wgpu::Device, targets: &SceneTargets) -> Self {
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
            bind_group_layouts: &[
                Some(targets.camera_bgl),
                Some(&pose_bgl),
                Some(&material_bgl),
            ],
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
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: targets.color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: targets.color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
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
                format: targets.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: if targets.depth_format.has_stencil_aspect() {
                    let face = wgpu::StencilFaceState {
                        compare: wgpu::CompareFunction::Always,
                        fail_op: wgpu::StencilOperation::Keep,
                        depth_fail_op: wgpu::StencilOperation::Keep,
                        pass_op: wgpu::StencilOperation::Replace,
                    };
                    wgpu::StencilState {
                        front: face,
                        back: face,
                        read_mask: crate::sspl::CHARA_STENCIL_BIT,
                        write_mask: 0xff,
                    }
                } else {
                    wgpu::StencilState::default()
                },
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let data_sampler = slot_sampler(device, TextureAddress::Wrap, TextureAddress::Wrap);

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

        let shadow_pipeline = targets.shadow.caster_pipeline(
            device,
            "chara-shadow",
            "vs_skinned",
            None,
            GpuSkinnedVertex::layout(),
            &pose_bgl,
        );

        Self {
            pipeline,
            shadow_pipeline,
            shadow: targets.shadow.clone(),
            pose_bgl,
            material_bgl,
            data_sampler,
            dyt_sampler,
        }
    }
}

/// How an action's clip takes over from the last one. Kept by the sim
/// (`MobAction::blend_weight`, `MobAction::root_shift`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ActionBlend {
    pub weight: f32,
    pub root_shift: Vec3,
    /// `MobAction::tail_pose`.
    pub tail: Option<LayerPose>,
    /// `MobAction::face_poses`.
    pub faces: [Option<LayerPose>; 2],
    /// `MobAction::gaze`.
    pub gaze: Option<[[f32; 2]; 2]>,
}

/// A toon ramp that actions can change.
struct ToonRamp {
    texture: wgpu::Texture,
    /// The costume's table.
    own: DdsImage,
    /// [`toki_formats::chara::CharaTexture::tables`].
    tables: Vec<Option<DdsImage>>,
}

/// Animations of the tail or the face, which are laid over the body's, and
/// their player.
struct LayerBank {
    ean: Arc<Ean>,
    sequencer: AnimationSequencer,
}

impl LayerBank {
    fn new(ean: &Arc<Ean>) -> Self {
        Self {
            sequencer: AnimationSequencer::new(ean),
            ean: ean.clone(),
        }
    }

    /// The bones as a clip has them at a frame.
    fn pose(&mut self, (clip, frame): (i16, f32)) -> Option<&AnimationPose> {
        self.sequencer
            .set_id(&self.ean, usize::try_from(clip).ok()?);
        self.sequencer.set_frame(frame);
        self.sequencer
            .calculate(&self.ean)
            .then_some(&self.sequencer.pose)
    }
}

/// How far a pupil's picture moves with its bone (`Chara::UpdateEyes`).
fn pupil_offset(moved: Vec3, eye_scale: [f32; 2]) -> [f32; 2] {
    [0, 1].map(|i| {
        let scale = if eye_scale[i] > 0.0 {
            eye_scale[i]
        } else {
            1.0
        };
        -moved[i] * 7.5 * scale
    })
}

/// How far it moves for `MobAction::gaze` (`ApplyGaze`).
fn gaze_offset(gaze: [f32; 2], eye_scale: [f32; 2]) -> [f32; 2] {
    [(0, 1.25), (1, 1.0 / 0.7)].map(|(i, unit)| {
        let scale = if eye_scale[i] > 0.0 {
            eye_scale[i] * unit
        } else {
            1.0
        };
        gaze[i] * scale
    })
}

/// The animation banks of a character, each with its own player.
struct AnimBanks {
    ean: Option<Arc<Ean>>,
    sequencer: Option<AnimationSequencer>,
    /// Borrowed attacker `#EAN` and sequencer while this character is grabbed
    /// (`LockSkillDamage` playing the attacker's throw-victim clip).
    borrowed_ean: Option<(u32, i16, Arc<Ean>)>,
    borrowed_sequencer: Option<AnimationSequencer>,
    /// `CMN.ean` (BAC EAN type 0) and its own player.
    cmn_ean: Option<Arc<Ean>>,
    cmn_sequencer: Option<AnimationSequencer>,
    /// The poses of a quest's scenes (BAC EAN type 2) and their player.
    event: Option<SkillBank>,
    /// The skills' `.ean` files (BAC EAN types 12 to 20) and their players.
    skills: [Option<SkillBank>; toki_formats::skill::SLOT_COUNT],
    /// Those of the skills that a form changes, or the user's own while they
    /// are changed.
    other_skills: SkillChanges<SkillBank>,
    has_form_skills: bool,
}

type SkillBank = (Arc<Ean>, AnimationSequencer);

impl AnimBanks {
    /// [`Self::skills`] of a character, and [`Self::other_skills`].
    fn of_skills(
        asset: &CharaAsset,
    ) -> (
        [Option<SkillBank>; toki_formats::skill::SLOT_COUNT],
        SkillChanges<SkillBank>,
    ) {
        let bank = |skill: &Option<SkillAsset>| {
            let ean = skill.as_ref()?.ean.clone()?;
            let sequencer = AnimationSequencer::new(&ean);
            Some((ean, sequencer))
        };
        let form = asset.form_skills.iter();
        (
            std::array::from_fn(|slot| bank(&asset.skills[slot])),
            form.map(|(slot, skill)| (*slot, bank(skill))).collect(),
        )
    }

    fn use_form_skills(&mut self, on: bool) {
        if self.has_form_skills != on {
            self.has_form_skills = on;
            for (slot, bank) in &mut self.other_skills {
                std::mem::swap(&mut self.skills[*slot], bank);
            }
        }
    }

    /// An animation bank and its player.
    fn bank(&mut self, ean_type: i16, borrowed: bool) -> Option<(&Ean, &mut AnimationSequencer)> {
        match ean_type {
            0 => Some((self.cmn_ean.as_deref()?, self.cmn_sequencer.as_mut()?)),
            _ if borrowed => {
                let (_, _, ean) = self.borrowed_ean.as_ref()?;
                Some((ean.as_ref(), self.borrowed_sequencer.as_mut()?))
            }
            POSES_TYPE => {
                let (ean, sequencer) = self.event.as_mut()?;
                Some((&**ean, sequencer))
            }
            5 => Some((self.ean.as_deref()?, self.sequencer.as_mut()?)),
            _ => {
                let (ean, sequencer) = self.skills[skill_bank_slot(ean_type)?].as_mut()?;
                Some((&**ean, sequencer))
            }
        }
    }
}

/// One uploaded skinned character with its own skeleton, full `#EAN` animation bank,
/// `AnimationSequencer`, cross-fade blender, and GPU pose buffer.
pub struct CharaGpu {
    skeleton: Esk,
    inv_bind: Vec<Mat4>,
    /// `CharaAsset::bone_scales`.
    bone_scales: Vec<(usize, [f32; 3])>,
    bind_world: Vec<Mat4>,
    banks: AnimBanks,
    /// For characters with a tail.
    tail: Option<LayerBank>,
    /// The face, and the forehead of those who have it apart.
    faces: [Option<LayerBank>; 2],
    /// `CharaDef::eye_scale`.
    eye_scale: [f32; 2],
    /// See [`Self::set_mouth`].
    mouth: Vec<(i16, f32)>,
    /// The bank the last [`Self::play_action_clip`] picked: 0 = `CMN.ean`,
    /// 5 = the character's `.ean`, 12 to 20 = a skill's (or `borrowed_ean`
    /// when `use_borrowed`).
    active_bank: i16,
    use_borrowed: bool,
    /// The clip the sim's action asked for `(bank, clip_id, borrowed_owner)`,
    /// and the axes it is held on.
    action_clip: Option<(i16, usize, Option<u32>)>,
    pin_axes: u32,
    action_blend: ActionBlend,
    toon_ramps: Vec<ToonRamp>,
    /// The table that they show instead of the costume's.
    toon_table: Option<i16>,
    /// [`CharaAsset::code`].
    code: String,
    blender: AnimLayerBlender,
    pose_buffer: wgpu::Buffer,
    pose_bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    draws: Vec<CharaDrawCall>,
    shared_cbuffers: SharedCbuffers,
    model: Mat4,
    skin: Vec<Mat4>,
    /// Hair, belts and the like, and the battle's update that they are drawn at.
    swinging: Vec<Secondary>,
    tick: Option<u64>,
    /// The other looks of the character, by the part set of a transformation
    /// or `None` for the costume.
    wardrobe: Vec<(Option<u32>, CharaGpu)>,
    /// Which one it has now.
    worn: Option<u32>,
    /// The other characters that it can be, by the stage of its awoken skill
    /// or `None` for itself, and which one it is now.
    others: Vec<(Option<i16>, CharaGpu)>,
    now: Option<i16>,
    _textures: Vec<wgpu::Texture>,
    _buffers: Vec<wgpu::Buffer>,
}

/// [`CharaGpu::wardrobe`] and [`CharaGpu::others`].
type Forms = (Vec<(Option<u32>, CharaGpu)>, Vec<(Option<i16>, CharaGpu)>);

impl CharaGpu {
    /// Uploads what the skills of a character turn it into.
    fn forms_of(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &CharaPipeline,
        asset: &CharaAsset,
        mut game_shaders: Option<&mut GameShaderCache>,
        environment_toon: Option<&DdsImage>,
        dyn_toon_light: Option<&DdsImage>,
    ) -> Forms {
        let mut upload = |asset: &CharaAsset| {
            Self::new(
                device,
                queue,
                shared,
                asset,
                game_shaders.as_deref_mut(),
                environment_toon,
                dyn_toon_light,
            )
        };
        let forms = asset.forms.iter();
        let forms = forms
            .map(|(set, form)| (Some(*set), upload(form)))
            .collect();
        let charas = asset.form_charas.iter();
        let charas = charas.map(|(stage, chara)| (Some(*stage), upload(chara)));
        (forms, charas.collect())
    }

    /// Turns it back into itself, with the skills of `asset` in the place of
    /// those it had. Its model stays.
    #[allow(clippy::too_many_arguments)]
    pub fn set_skills(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &CharaPipeline,
        asset: &CharaAsset,
        game_shaders: Option<&mut GameShaderCache>,
        environment_toon: Option<&DdsImage>,
        dyn_toon_light: Option<&DdsImage>,
    ) {
        self.become_chara(None);
        self.wear(None);
        self.set_toon_table(device, queue, None);
        (self.wardrobe, self.others) = Self::forms_of(
            device,
            queue,
            shared,
            asset,
            game_shaders,
            environment_toon,
            dyn_toon_light,
        );
        (self.banks.skills, self.banks.other_skills) = AnimBanks::of_skills(asset);
        self.banks.has_form_skills = false;
        self.action_clip = None;
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &CharaPipeline,
        asset: &CharaAsset,
        mut game_shaders: Option<&mut GameShaderCache>,
        environment_toon: Option<&DdsImage>,
        dyn_toon_light: Option<&DdsImage>,
    ) -> Self {
        let shaders = game_shaders.as_deref_mut();
        let (wardrobe, others) = Self::forms_of(
            device,
            queue,
            shared,
            asset,
            shaders,
            environment_toon,
            dyn_toon_light,
        );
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

        let upload = |image: &DdsImage, srgb: bool| {
            texture::upload(device, queue, "chara-texture", image, srgb)
        };
        let mut textures: Vec<wgpu::Texture> = asset
            .textures
            .iter()
            .map(|t| upload(&t.image, t.srgb))
            .collect();
        let ramps = asset.textures.iter().zip(&textures);
        let toon_ramps = ramps
            .filter(|(t, _)| t.tables.len() > 1)
            .map(|(t, texture)| ToonRamp {
                texture: texture.clone(),
                own: t.image.clone(),
                tables: t.tables.clone(),
            })
            .collect();
        // Fallback neutral linear DATA texture (zero ink/shadow) + white sRGB DYT fallback.
        let neutral_data = upload(&texture::plain([0, 0, 0, 128]), false);
        textures.push(neutral_data);
        let neutral_data_idx = textures.len() - 1;

        let white_dyt = upload(&texture::plain([255; 4]), true);
        textures.push(white_dyt);
        let white_dyt_idx = textures.len() - 1;

        // The stage's environment toon texture; black adds nothing.
        let black = texture::plain([0, 0, 0, 255]);
        let environment = upload(environment_toon.unwrap_or(&black), false);
        textures.push(environment);
        let environment_idx = textures.len() - 1;

        // Shared DynToon dynamic point-light ramp (`data/lighting/cmn_toon/cmn.emb`);
        // black adds nothing when missing.
        let dyn_toon_tex = upload(dyn_toon_light.unwrap_or(&black), false);
        textures.push(dyn_toon_tex);
        let dyn_toon_idx = textures.len() - 1;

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
        let mut shared_cbuffers = SharedCbuffers::default();
        let scene_textures = SceneTextures::new(device, queue, &shared.shadow);

        let mut slot_samplers: HashMap<(TextureAddress, TextureAddress), wgpu::Sampler> =
            HashMap::new();
        for slot in asset.draws.iter().flat_map(|d| d.material.slots).flatten() {
            slot_samplers
                .entry((slot.address_u, slot.address_v))
                .or_insert_with(|| slot_sampler(device, slot.address_u, slot.address_v));
        }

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
                .and_then(|e| {
                    game_shaders
                        .as_deref_mut()?
                        .technique(device, &e.shader, VertexSource::Skinned)
                })
                .and_then(|technique| {
                    let material = DrawMaterial {
                        emm: d.emm.clone(),
                        tiles: m.tiles.to_vec(),
                        mirrored: false,
                        fighter: true,
                        tint: d.tint,
                        anim: Default::default(),
                        battle_damage: None,
                    };
                    GameDraw::new(
                        device,
                        technique,
                        material,
                        &mut shared_cbuffers,
                        &scene_textures,
                        |b| {
                            use toki_formats::dxbc::wgsl::{ResourceKind, TextureDim};
                            if matches!(
                                b.kind,
                                ResourceKind::Texture {
                                    dim: TextureDim::Cube,
                                    ..
                                }
                            ) {
                                return None;
                            }
                            Some(match texture_role(b.name.as_deref(), b.register) {
                                TextureRole::Slot(i) => {
                                    let missing = if i == 1 {
                                        neutral_data_idx
                                    } else {
                                        white_dyt_idx
                                    };
                                    let slot = m.slots.get(i).copied().flatten();
                                    &raw_views[slot.map_or(missing, |s| s.texture)]
                                }
                                TextureRole::Toon => &raw_views[m.dyt_tex.unwrap_or(white_dyt_idx)],
                                TextureRole::DynToonLight => &raw_views[dyn_toon_idx],
                                TextureRole::EnvironmentToon => &raw_views[environment_idx],
                                TextureRole::White => &raw_views[white_dyt_idx],
                            })
                        },
                        |b| {
                            Some(match texture_role(b.name.as_deref(), b.register) {
                                TextureRole::Toon
                                | TextureRole::DynToonLight
                                | TextureRole::EnvironmentToon => &shared.dyt_sampler,
                                TextureRole::Slot(i) => m
                                    .slots
                                    .get(i)
                                    .copied()
                                    .flatten()
                                    .and_then(|s| slot_samplers.get(&(s.address_u, s.address_v)))
                                    .unwrap_or(&shared.data_sampler),
                                TextureRole::White => &shared.data_sampler,
                            })
                        },
                    )
                });

            draws.push(CharaDrawCall {
                bind_group,
                first_index,
                index_count: d.indices.len() as u32,
                base_vertex,
                casts_shadow: MaterialState::from_emm(d.emm.as_ref()).blend == Blend::Opaque,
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
        let sequencer = ean.as_deref().map(|bank| {
            let mut seq = AnimationSequencer::new(bank);
            seq.looped = true;
            seq.set_id(bank, 0);
            seq
        });
        let cmn_ean = asset.cmn_ean.clone();
        let cmn_sequencer = cmn_ean.as_deref().map(AnimationSequencer::new);
        let event = asset.event_motions.as_ref().map(|event| {
            let sequencer = AnimationSequencer::new(&event.poses);
            (event.poses.clone(), sequencer)
        });
        let (skills, other_skills) = AnimBanks::of_skills(asset);
        let blender = AnimLayerBlender::new(&asset.skeleton);
        let has_bone = |name: &str| asset.skeleton.find_bone_index(name).is_some();
        let tail = asset
            .tail_ean
            .as_ref()
            .filter(|_| has_bone(TAIL_BONE))
            .map(LayerBank::new);
        let faces = [0, 1].map(|i| asset.face_eans[i].as_ref().map(LayerBank::new));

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

        let bind_world: Vec<Mat4> = asset.inv_bind.iter().map(|m| m.inverse()).collect();

        Self {
            skeleton: asset.skeleton.clone(),
            inv_bind: asset.inv_bind.clone(),
            bone_scales: asset.bone_scales.clone(),
            bind_world,
            banks: AnimBanks {
                ean,
                sequencer,
                borrowed_ean: None,
                borrowed_sequencer: None,
                cmn_ean,
                cmn_sequencer,
                event,
                skills,
                other_skills,
                has_form_skills: false,
            },
            tail,
            faces,
            eye_scale: asset.eye_scale,
            mouth: Vec::new(),
            active_bank: 5,
            use_borrowed: false,
            action_clip: None,
            pin_axes: 0,
            action_blend: ActionBlend::default(),
            toon_ramps,
            toon_table: None,
            code: asset.code.clone(),
            blender,
            pose_buffer,
            pose_bind_group,
            vertex_buffer,
            index_buffer,
            draws,
            shared_cbuffers,
            model: Mat4::IDENTITY,
            skin: Vec::new(),
            swinging: (asset.swinging.iter())
                .filter_map(|part| Secondary::new(&part.scd, &asset.skeleton, &part.bone))
                .collect(),
            tick: None,
            wardrobe,
            worn: None,
            others,
            now: None,
            _textures: textures,
            _buffers: buffers,
        }
    }

    /// Turns it into another character with a body and animations of its own,
    /// or back into itself. One that is not there changes nothing.
    pub fn become_chara(&mut self, stage: Option<i16>) {
        use std::mem::swap;
        if stage == self.now {
            return;
        }
        let Some(i) = self.others.iter().position(|(s, _)| *s == stage) else {
            return;
        };
        let (_, mut other) = self.others.swap_remove(i);
        let before = self.now;
        swap(self, &mut other);
        swap(&mut self.others, &mut other.others);
        swap(&mut self.mouth, &mut other.mouth);
        self.model = other.model;
        self.now = stage;
        // Its clip starts anew, without a blend from what it did last.
        self.action_clip = None;
        self.others.push((before, other));
    }

    /// Has the animations of the skills of its form in their slots, or those of
    /// its own.
    pub fn use_form_skills(&mut self, on: bool) {
        self.banks.use_form_skills(on);
    }

    /// Puts on the part set of a transformation, or the costume. One that is
    /// not there leaves the character as it is.
    pub fn wear(&mut self, set: Option<u32>) {
        use std::mem::swap;
        if set == self.worn {
            return;
        }
        let Some(i) = self.wardrobe.iter().position(|(s, _)| *s == set) else {
            return;
        };
        let (_, mut other) = self.wardrobe.swap_remove(i);
        let before = self.worn;
        swap(self, &mut other);
        // What it does goes on, and only the costume has the animations.
        swap(&mut self.wardrobe, &mut other.wardrobe);
        swap(&mut self.others, &mut other.others);
        swap(&mut self.now, &mut other.now);
        swap(&mut self.banks, &mut other.banks);
        swap(&mut self.tail, &mut other.tail);
        swap(&mut self.mouth, &mut other.mouth);
        swap(&mut self.active_bank, &mut other.active_bank);
        swap(&mut self.use_borrowed, &mut other.use_borrowed);
        swap(&mut self.action_clip, &mut other.action_clip);
        swap(&mut self.pin_axes, &mut other.pin_axes);
        swap(&mut self.action_blend, &mut other.action_blend);
        self.model = other.model;
        self.worn = set;
        self.wardrobe.push((before, other));
    }

    /// Shared reference to one of this character's own `#EAN` animation banks
    /// (borrowed by grab victims while playing the attacker's throw-victim
    /// clips).
    pub fn ean(&self, ean_type: i16) -> Option<Arc<Ean>> {
        if ean_type == 5 {
            return self.banks.ean.clone();
        }
        let (ean, _) = self.banks.skills[skill_bank_slot(ean_type)?].as_ref()?;
        Some(Arc::clone(ean))
    }

    /// How many draws run with the game's own shaders.
    pub fn game_shader_draws(&self) -> usize {
        self.draws.iter().filter(|d| d.game.is_some()).count()
    }

    /// Refills the game shaders' constant buffers for this frame (after
    /// [`Self::update_pose`]).
    pub fn update_game_constants(&mut self, queue: &wgpu::Queue, view: &SceneView) {
        self.update_game_constants_with_fade(queue, view, |_| FadeColors::default());
    }

    /// Refills the game shaders' constant buffers with the `#ECF` color fade of each material.
    pub fn update_game_constants_with_fade(
        &mut self,
        queue: &wgpu::Queue,
        view: &SceneView,
        fade: impl Fn(&str) -> FadeColors,
    ) {
        self.update_game_constants_with_effects(
            queue,
            view,
            fade,
            view.lighting.chara_light_world(view.view),
            CharaDynToonLight::OFF,
            CharaSubBufferParams::default(),
            [false; 2],
        );
    }

    /// Refills the game shaders' constant buffers with an active `#ECF` color
    /// fade, per-character DynToon point lighting
    /// (`LightingInterface::assignLightChara`), the BAC type `0x17`
    /// character sub-buffer parameters and the marks of a beating that show.
    #[allow(clippy::too_many_arguments)]
    pub fn update_game_constants_with_effects(
        &mut self,
        queue: &wgpu::Queue,
        view: &SceneView,
        fade: impl Fn(&str) -> FadeColors,
        light: KeyLight,
        dyn_toon: CharaDynToonLight,
        sub_buffer: CharaSubBufferParams,
        battle_damage: [bool; 2],
    ) {
        let mut frame = FrameConstants {
            view: view.view,
            projection: view.projection,
            model: self.model,
            eye: view.eye,
            shadow: &view.shadow,
            lighting: view.lighting,
            light,
            hemisphere: view.lighting.chara_hemisphere,
            time: view.time,
            elapsed_time: 0.0,
            object_color: Vec4::ONE,
            fade: FadeColors::default(),
            dyn_toon,
            glare_target: GlareTarget::Stage,
            sub_buffer,
            screen: view.screen,
            skin: &self.skin,
            overrides: view.overrides,
        };
        self.shared_cbuffers.update(queue, &frame);
        for g in self.draws.iter_mut().filter_map(|d| d.game.as_mut()) {
            frame.fade = fade(g.material_name());
            g.set_battle_damage(battle_damage);
            g.update(queue, &frame);
        }
    }

    /// World matrix of this fighter from the last [`Self::update_pose`].
    pub fn world_matrix(&self) -> Mat4 {
        self.model
    }

    /// World-space transform of a bone by exact or case-insensitive name.
    pub fn bone_world_matrix(&self, name: &str) -> Option<Mat4> {
        let idx = self
            .skeleton
            .bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(name))?;
        let skin = self.skin.get(idx).copied().unwrap_or(Mat4::IDENTITY);
        let bind = self.bind_world.get(idx).copied().unwrap_or(Mat4::IDENTITY);
        Some(self.model * skin * bind)
    }

    /// Where each posed bone is relative to its parent, in the order of
    /// [`Self::bone_world_matrices`].
    pub fn bone_offsets(&self, bones: &[(String, Mat4)]) -> Vec<glam::Vec3> {
        self.skeleton
            .bones
            .iter()
            .zip(bones)
            .map(|(b, (_, world))| {
                let parent = b
                    .parent
                    .and_then(|p| bones.get(p))
                    .map_or(self.model, |(_, m)| *m);
                parent.inverse().transform_point3(world.w_axis.truncate())
            })
            .collect()
    }

    /// All posed bone world matrices keyed by bone name (for `VfxOwnerState`).
    pub fn bone_world_matrices(&self) -> Vec<(String, Mat4)> {
        self.skeleton
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let skin = self.skin.get(i).copied().unwrap_or(Mat4::IDENTITY);
                let bind = self.bind_world.get(i).copied().unwrap_or(Mat4::IDENTITY);
                (b.name.clone(), self.model * skin * bind)
            })
            .collect()
    }

    /// World position of the chest bone, where the game measures the light that reaches a
    /// character (`Chara::ApplyLight`, node slot 1).
    pub fn chest_position(&self) -> Option<glam::Vec3> {
        let i = self
            .skeleton
            .bones
            .iter()
            .position(|b| b.name == "b_C_Chest")?;
        let local = *self.skin.get(i)? * *self.bind_world.get(i)?;
        Some((self.model * local).w_axis.truncate())
    }

    /// Switches the active `#EAN` clip with an optional cross-fade duration in seconds.
    pub fn play_clip(&mut self, clip_id: usize, looped: bool, mirrored: bool, blend_sec: f32) {
        if let (Some(ean), Some(seq)) = (&self.banks.ean, &mut self.banks.sequencer) {
            self.blender.start_transition(blend_sec);
            seq.looped = looped;
            seq.mirrored = mirrored;
            seq.set_id(ean, clip_id);
        }
    }

    /// Plays the clip a BAC animation item names: `ean_type` 0 is
    /// `CMN.ean`, 5 the character's own. The sim drives the frame (see
    /// [`Self::update_pose`]), so the clip never loops on its own. Changing
    /// clips cross-fades as `blend` says. `flags` are the item's BAC flags:
    /// on their `pinned_axes` the sim moves the body, or nothing does, so
    /// the pose keeps `b_C_Base` at its bind position there. Returns false
    /// when that bank or clip is not loaded. Can borrow another character's
    /// `#EAN` bank for `ean_type == 5` (used by grab victims in `LockSkillDamage`).
    pub fn play_action_clip_with_owner(
        &mut self,
        ean_type: i16,
        clip_id: usize,
        flags: u32,
        blend: ActionBlend,
        borrowed: Option<(u32, Arc<Ean>)>,
    ) -> bool {
        let mut borrowed_owner = None;
        if ean_type != 0
            && let Some((owner_id, b_ean)) = borrowed
        {
            let key = (owner_id, ean_type);
            // The owner can have turned into someone with other animations.
            let is_same = |(id, ty, ean): &(u32, i16, Arc<Ean>)| {
                (*id, *ty) == key && Arc::ptr_eq(ean, &b_ean)
            };
            if !self.banks.borrowed_ean.as_ref().is_some_and(is_same) {
                self.banks.borrowed_sequencer = Some(AnimationSequencer::new(&b_ean));
                self.banks.borrowed_ean = Some((owner_id, ean_type, b_ean));
            }
            borrowed_owner = Some(owner_id);
        }
        let is_borrowed = borrowed_owner.is_some();
        let Some((ean, _)) = self.banks.bank(ean_type, is_borrowed) else {
            return false;
        };
        if ean.clip(clip_id).is_none() {
            return false;
        }
        self.pin_axes = pinned_axes(flags);
        self.action_blend = blend;
        let key = (ean_type, clip_id, borrowed_owner);
        if self.action_clip == Some(key) {
            self.use_borrowed = is_borrowed;
            self.active_bank = ean_type;
            return true;
        }
        if self.action_clip.is_some() {
            self.blender.capture();
        }
        self.action_clip = Some(key);
        self.active_bank = ean_type;
        self.use_borrowed = is_borrowed;
        if let Some((ean, seq)) = self.banks.bank(ean_type, is_borrowed) {
            seq.looped = false;
            seq.mirrored = false;
            seq.set_id(ean, clip_id);
        }
        true
    }

    /// Evaluates the active animation pose at `frame` via `AnimationSequencer` +
    /// `SkeletonAnimator::Visit` and uploads its world & bone skinning matrices.
    /// `stand` puts the body in the world; `pitch` tilts it about its pelvis
    /// (`Chara::vf03`, 0x1402861b0), and `bend` turns the chest on top of the
    /// clip (`MobAction::chest_bend`). Returns the first two together.
    ///
    /// Hair and cloth hang still unless [`Self::set_tick`] says how much time
    /// has gone by.
    pub fn update_pose(
        &mut self,
        queue: &wgpu::Queue,
        stand: Mat4,
        pitch: f32,
        bend: Quat,
        frame: f32,
    ) -> Mat4 {
        let chest = self.skeleton.find_bone_index(CHEST_BONE);
        let mut skin = if let Some((ean, seq)) =
            self.banks.bank(self.active_bank, self.use_borrowed)
        {
            seq.set_frame(frame);
            if seq.calculate(ean) {
                if self.action_clip.is_some()
                    && let (Some(ni), Some(bone)) = (
                        seq.pose.find_node(ROOT_BONE),
                        self.skeleton
                            .bones
                            .iter()
                            .find(|b| b.name.eq_ignore_ascii_case(ROOT_BONE)),
                    )
                {
                    let p = &mut seq.pose.transforms[ni].position;
                    let bind = bone.relative.position;
                    let shift = self.action_blend.root_shift.to_array();
                    for axis in 0..3 {
                        if self.pin_axes & (1 << axis) != 0 {
                            p[axis] = bind[axis];
                        } else {
                            p[axis] += shift[axis];
                        }
                    }
                }
                let action = self.action_clip.map(|_| self.action_blend);
                let tail = action
                    .and_then(|a| a.tail)
                    .and_then(|t| Some((t, self.tail.as_mut()?)));
                let mut layers = Vec::new();
                if let Some((tail, bank)) = tail {
                    if let Some(pose) = tail.from.and_then(|from| bank.pose(from)) {
                        self.blender.overwrite_captured(pose);
                    }
                    layers.extend(bank.pose(tail.clip).map(|pose| PoseLayer {
                        pose,
                        weight: tail.weight,
                        from: None,
                    }));
                }
                // A mouth that speaks lies over the face (`Chara::vf02`), as the
                // clips of the same bank that are mixed for it.
                let mut mouth = Vec::new();
                if let Some(bank) = &mut self.faces[0] {
                    let mut sum = 1.0 - self.mouth.iter().map(|(_, share)| share).sum::<f32>();
                    for &(clip, share) in &self.mouth {
                        sum += share;
                        let pose = bank.pose((clip, 0.0)).cloned();
                        mouth.extend(pose.map(|pose| (pose, share / sum)));
                    }
                }
                // Both poses of a face come from one player.
                let faces = action.map(|a| a.faces).unwrap_or_default();
                let mut before = [None, None];
                for ((face, bank), before) in faces.iter().zip(&mut self.faces).zip(&mut before) {
                    let (Some(face), Some(bank)) = (face, bank) else {
                        continue;
                    };
                    let from = face.from.filter(|_| face.weight < 1.0);
                    *before = from.and_then(|from| bank.pose(from)).cloned();
                    layers.extend(bank.pose(face.clip).map(|pose| PoseLayer {
                        pose,
                        weight: face.weight,
                        from: before.as_ref(),
                    }));
                }
                layers.extend(mouth.iter().map(|(pose, weight)| PoseLayer {
                    pose,
                    weight: *weight,
                    from: None,
                }));
                let blended = if let Some(blend) = action {
                    self.blender.evaluate_at(&seq.pose, blend.weight, ROOT_BONE)
                } else {
                    self.blender.evaluate(&seq.pose, 1.0 / 60.0)
                };
                apply_pose_to_skeleton(
                    &self.skeleton,
                    &self.inv_bind,
                    blended,
                    EanComposition::Direct,
                    &layers,
                    &self.bone_scales,
                    chest.map(|i| (i, bend)),
                )
            } else {
                vec![Mat4::IDENTITY; self.skeleton.bones.len()]
            }
        } else {
            vec![Mat4::IDENTITY; self.skeleton.bones.len()]
        };
        let middle = self
            .skeleton
            .find_bone_index(PELVIS_BONE)
            .and_then(|i| Some(*skin.get(i)? * *self.bind_world.get(i)?))
            .map_or(Vec3::ZERO, |m| m.w_axis.truncate());
        let model = stand
            * Mat4::from_translation(middle)
            * Mat4::from_rotation_x(pitch)
            * Mat4::from_translation(-middle);
        if let Some(tick) = self.tick.filter(|_| !self.swinging.is_empty()) {
            let mut globals: Vec<Mat4> = (skin.iter().zip(&self.bind_world))
                .map(|(skin, bind)| *skin * *bind)
                .collect();
            for part in &mut self.swinging {
                part.run_to(tick, model, &globals);
                part.apply(&mut globals);
            }
            for ((skin, global), inv_bind) in skin.iter_mut().zip(&globals).zip(&self.inv_bind) {
                *skin = *global * *inv_bind;
            }
        }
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
        self.update_eyes();
        model
    }

    /// The update (of 60 a second) that the next pose is for, or `None` to
    /// have hair and cloth hang still.
    pub fn set_tick(&mut self, tick: Option<u64>) {
        self.tick = tick;
    }

    /// Reads this shadow map from now on, in all its clothes and forms.
    pub(crate) fn bind_shadow(&mut self, device: &wgpu::Device, map: &wgpu::TextureView) {
        for draw in &mut self.draws {
            if let Some(game) = &mut draw.game {
                game.bind_shadow(device, map);
            }
        }
        let clothes = self.wardrobe.iter_mut().map(|(_, chara)| chara);
        let forms = self.others.iter_mut().map(|(_, chara)| chara);
        for chara in clothes.chain(forms) {
            chara.bind_shadow(device, map);
        }
    }

    /// The clips of the face that a voice moves the mouth with, each with its
    /// share (`toki_audio::lips::MouthMix`), until the next call.
    pub fn set_mouth(&mut self, mix: &[(i16, f32)]) {
        self.mouth.clear();
        self.mouth.extend_from_slice(mix);
    }

    /// The table for [`Self::set_toon_table`] in a transformation of this kind.
    pub fn form_toon_table(&self, kind: i16) -> Option<i16> {
        form_toon_table(kind, &self.code)
    }

    /// Colours the character with another table of its toon ramps, or the
    /// costume's. A ramp without that table keeps the colours it has.
    pub fn set_toon_table(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        table: Option<i16>,
    ) {
        if table == self.toon_table {
            return;
        }
        self.toon_table = table;
        for ramp in &self.toon_ramps {
            let image = match table {
                None => Some(&ramp.own),
                Some(i) => usize::try_from(i)
                    .ok()
                    .and_then(|i| ramp.tables.get(i)?.as_ref()),
            };
            if let Some(image) = image
                && !texture::replace(device, queue, &ramp.texture, image)
            {
                log::warn!("toon table {table:?} differs in size or format");
            }
        }
    }

    /// Moves the pictures of the pupils: with their bones, or where the action
    /// makes the fighter look (`ApplyGaze`, 0x1402a1fe0).
    fn update_eyes(&mut self) {
        let gaze = self.action_clip.and(self.action_blend.gaze);
        for (eye, materials) in EYE_MATERIALS.iter().enumerate() {
            let offset = match gaze {
                Some(gaze) => gaze_offset(gaze[eye], self.eye_scale),
                None => {
                    let Some(moved) = self.moved_from_bind(IRIS_BONES[eye]) else {
                        continue;
                    };
                    pupil_offset(moved, self.eye_scale)
                }
            };
            for game in self.draws.iter_mut().filter_map(|d| d.game.as_mut()) {
                let name = game.material_name();
                if materials.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                    let mut anim = MaterialAnimOverrides::default();
                    anim.uv_scrolls[0] = Some(offset);
                    game.set_anim_overrides(anim);
                }
            }
        }
    }

    /// How far a bone is from its place at rest, beside its parent.
    fn moved_from_bind(&self, name: &str) -> Option<Vec3> {
        let i = self.skeleton.find_bone_index(name)?;
        let world = |i: usize| Some(*self.skin.get(i)? * *self.bind_world.get(i)?);
        let parent = match self.skeleton.bones[i].parent {
            Some(parent) => world(parent)?,
            None => Mat4::IDENTITY,
        };
        let at = parent
            .inverse()
            .transform_point3(world(i)?.w_axis.truncate());
        let [x, y, z, _] = self.skeleton.bones[i].relative.position;
        Some(at - Vec3::new(x, y, z))
    }

    /// Draws the fighter into the shadow map (after [`Self::update_pose`]).
    pub fn draw_shadow(&self, pass: &mut wgpu::RenderPass, shared: &CharaPipeline) {
        pass.set_pipeline(&shared.shadow_pipeline);
        pass.set_bind_group(1, &self.pose_bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for d in self.draws.iter().filter(|d| d.casts_shadow) {
            pass.draw_indexed(
                d.first_index..d.first_index + d.index_count,
                d.base_vertex,
                0..1,
            );
        }
    }

    /// `stencil` is what [`crate::chara_edge::stencil_reference`] gives.
    pub fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shared: &'a CharaPipeline,
        camera_bg: &'a wgpu::BindGroup,
        stencil: u32,
    ) {
        pass.set_pipeline(&shared.pipeline);
        pass.set_stencil_reference(stencil);
        pass.set_bind_group(0, camera_bg, &[]);
        pass.set_bind_group(1, &self.pose_bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut engine_pipeline_set = true;
        for d in &self.draws {
            let range = d.first_index..d.first_index + d.index_count;
            if let Some(g) = &d.game {
                pass.set_pipeline(&g.pipeline);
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

/// The sampler of a texture slot, with the address modes its submesh gives.
fn slot_sampler(device: &wgpu::Device, u: TextureAddress, v: TextureAddress) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("chara-slot-sampler"),
        address_mode_u: address_mode(u),
        address_mode_v: address_mode(v),
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    })
}
