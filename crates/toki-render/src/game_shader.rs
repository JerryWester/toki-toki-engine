//! Draws with the game's own shaders, for characters and stages.
//!
//! The game's compiled Direct3D 11 shaders are read from the user's
//! `data.cpk` at load time (`adam_shader/*.emz`), translated to WGSL by
//! [`toki_formats::dxbc::wgsl`], and run with the constants the engine fills
//! the way the game's CPU side does (`dbxv2_slop_decomp`). Nothing from the
//! game ships with the engine. Translations are kept in a [`WgslCache`].
//!
//! Constant buffers are filled by the variable names in each shader's
//! reflection data:
//!
//! - Matrices and the bone palette: `Eva::EmModel` / `ModelRenderer` upload
//!   three rows per bone at VS `c99` (`g_mMatrixPalette_VS`) and transposed
//!   world/view/projection matrices. The palette is resized here to hold
//!   every bone of the skeleton, so vertices keep skeleton-wide indices.
//! - Light vector and eye position in *object space*, rim, ambient, fog:
//!   [`crate::lighting`].
//! - Material colours, scales, scrolls, specular and reflection: the `.emm`
//!   parameters over the driver defaults (`EmShaderDriverParam.cpp`).
//! - DynToon light (`g_vColor0-2_PS` = PS `c94-96`, `g_vParam3-5_PS` =
//!   `c113-115`): `LightingInterface` only gives this source a colour for
//!   added point lights (effects), so diffuse, rim and specular are black.
//! - Colour customisation (`g_vColor7-11_PS` = `c101-105`): the colours of
//!   [`DrawMaterial::tint`], or the "no customisation" values of
//!   `DynToonRenderingUnitEmtc::SetShaderParameter`.
//! - Fade (`g_vFadeMulti/Rim/Add_PS`): `EmShaderContext` defaults.
//!
//! Anything else keeps the default stored in the shader, or zero.
//! - Shadow map lookups: [`crate::shadow`].

use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use glam::{Mat4, Vec3, Vec4};
use toki_formats::dxbc::wgsl::{self, ResourceKind, TextureDim, TextureSample, Translated};
use toki_formats::dxbc::{CbVariable, ConstantBuffer, Shader, Stage};
use toki_formats::emb::EmmMaterial;
use toki_formats::shader_archive::ShaderArchive;
use toki_formats::wgsl_cache::{SavedEntry, WgslCache, WgslKey};

use crate::builtin_shader;
use crate::lighting::{CharaDynToonLight, HemisphereLight, KeyLight, SceneLighting};
use crate::shadow::{ShadowFrame, ShadowMap};
use crate::sub_buffer::CharaSubBufferParams;
use crate::texture;

/// Bones a palette holds: every bone of the skeleton (see `chara::MAX_BONES`).
pub const PALETTE_BONES: u32 = crate::chara::MAX_BONES as u32;

/// How much of its first and second texture `T2_C_Blend_NoFog_PS` shows. The
/// skies of five stages (`BFice`, `BFvol`, `BFhel`, `BFlnc` and `BFnmb`) pair it
/// with a vertex shader that does not write these weights. A screenshot of the
/// game's `BFice` shows the first texture in full and not the second.
const SKY_LAYER_WEIGHTS: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

/// The cbuffer holding the bone palette, resized to [`PALETTE_BONES`].
const PALETTE_CBUFFER: &str = "vs_mtxplt_cb";

/// Which vertex buffer a technique reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VertexSource {
    /// `chara::GpuSkinnedVertex`, skinned by the palette.
    Skinned,
    /// `stage::GpuVertex`, already in world space.
    Stage,
    /// `vfx::VfxVertex`, dynamic/effect geometry (particles, traces, `#EMO` objects).
    Vfx,
}

/// Bytes per [`crate::vfx::VfxVertex`].
pub const VFX_VERTEX_SIZE: usize = 68;

impl VertexSource {
    fn stride(self) -> u64 {
        match self {
            Self::Skinned => crate::chara::SKINNED_VERTEX_SIZE as u64,
            Self::Stage => crate::stage::STAGE_VERTEX_SIZE as u64,
            Self::Vfx => VFX_VERTEX_SIZE as u64,
        }
    }

    /// Where a vertex input of a translated shader sits in this buffer.
    fn attribute(
        self,
        semantic: &str,
        index: u32,
        components: u32,
        component_type: u32,
    ) -> Option<(u64, wgpu::VertexFormat)> {
        use wgpu::VertexFormat as F;
        const FLOAT: u32 = 3;
        let float = |n| match n {
            1 => F::Float32,
            2 => F::Float32x2,
            3 => F::Float32x3,
            _ => F::Float32x4,
        };
        // Only inputs no wider than what the buffer holds.
        let floats = |offset, width| {
            (component_type == FLOAT && components <= width).then(|| (offset, float(components)))
        };
        match (self, semantic, index) {
            (_, "POSITION", 0) => floats(0, 3),
            (_, "NORMAL", 0) => floats(12, 3),
            (Self::Skinned | Self::Stage, "TEXCOORD", 0) => floats(24, 2),
            (Self::Skinned, "BLENDINDICES", 0) => match (component_type, components) {
                (2, 4) => Some((32, F::Sint32x4)),
                (1, 4) => Some((32, F::Uint32x4)),
                _ => None,
            },
            (Self::Skinned, "BLENDWEIGHT", 0) => floats(48, 4),
            (Self::Stage, "TEXCOORD", 1) => floats(32, 2),
            (Self::Stage, "COLOR", 0) if component_type == FLOAT => Some((40, F::Unorm8x4)),
            (Self::Stage, "TANGENT", 0) => floats(44, 3),
            (Self::Vfx, "TANGENT", 0) => floats(24, 3),
            (Self::Vfx, "TEXCOORD", 0) => floats(36, 2),
            (Self::Vfx, "TEXCOORD", 1) => floats(44, 2),
            (Self::Vfx, "COLOR", 0) => floats(52, 4),
            // Objects come with their bones already applied, and `g_bSkinning` is off for them, so
            // the shader never looks at what these two read.
            (Self::Vfx, "BLENDINDICES", 0) => match (component_type, components) {
                (2, 4) => Some((0, F::Sint32x4)),
                (1, 4) => Some((0, F::Uint32x4)),
                _ => None,
            },
            (Self::Vfx, "BLENDWEIGHT", 0) => floats(0, 4),
            _ => None,
        }
    }
}

/// How a material blends (`AlphaBlend` and `AlphaBlendType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Blend {
    Opaque,
    Alpha,
    Additive,
    Subtract,
}

/// The steps in which `Common::DecalManager` draws a crater: a closed shape around a hole. The
/// first three find where the scene is inside of it and move the depth of the scene back to the
/// bottom there, the last one paints it. Fighters are left out by [`crate::sspl::CHARA_STENCIL_BIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CarveStep {
    /// Counts the faces of the hole up that are in front of the scene.
    CountUp,
    /// Counts those of the lid down.
    CountDown,
    /// Moves the depth back where the counts differ, and evens them out.
    Deepen,
    /// Paints what [`Self::Deepen`] left.
    Paint,
}

impl CarveStep {
    pub const ALL: [Self; 4] = [Self::CountUp, Self::CountDown, Self::Deepen, Self::Paint];

    /// The bits that count faces.
    const COUNT_BITS: u32 = 0x7f;

    /// The stencil reference to draw with.
    pub fn stencil_reference(self) -> u32 {
        match self {
            Self::Deepen => 0,
            _ => crate::sspl::CHARA_STENCIL_BIT,
        }
    }

    fn state(self, material: MaterialState) -> (wgpu::StencilState, wgpu::CompareFunction, bool) {
        let (pass_op, depth_compare, depth_write) = match self {
            Self::CountUp => (
                wgpu::StencilOperation::IncrementWrap,
                wgpu::CompareFunction::LessEqual,
                false,
            ),
            Self::CountDown => (
                wgpu::StencilOperation::DecrementWrap,
                wgpu::CompareFunction::LessEqual,
                false,
            ),
            Self::Deepen => (
                wgpu::StencilOperation::IncrementWrap,
                wgpu::CompareFunction::GreaterEqual,
                true,
            ),
            // `DecalZTestFuncSettingMCbFunctor`.
            Self::Paint => (
                wgpu::StencilOperation::Keep,
                if material.depth_test {
                    wgpu::CompareFunction::Equal
                } else {
                    wgpu::CompareFunction::Always
                },
                material.depth_write,
            ),
        };
        let face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op,
        };
        let stencil = wgpu::StencilState {
            front: face,
            back: face,
            read_mask: match self {
                Self::Deepen => Self::COUNT_BITS,
                _ => crate::sspl::CHARA_STENCIL_BIT,
            },
            write_mask: match self {
                Self::Paint => 0,
                _ => Self::COUNT_BITS,
            },
        };
        (stencil, depth_compare, depth_write)
    }

    fn cull_mode(self, material: MaterialState) -> Option<wgpu::Face> {
        match self {
            Self::CountUp | Self::Deepen => Some(wgpu::Face::Back),
            Self::CountDown => Some(wgpu::Face::Front),
            Self::Paint => material.cull_back.then_some(wgpu::Face::Back),
        }
    }
}

/// The pipeline state an `.emm` material asks for
/// (`Eva::EmMaterial::BeginContext`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MaterialState {
    pub blend: Blend,
    /// Back faces are culled unless `BackFace` or `TwoSidedRender` is set.
    pub cull_back: bool,
    pub depth_test: bool,
    pub depth_write: bool,
    /// Drawn by a mirrored camera, which turns front faces around.
    pub mirrored: bool,
    /// A fighter's draw: its glow factors replace what is behind it even where
    /// its colour blends (`CharaMaterialController`'s translucent callback).
    pub fighter: bool,
    /// A crater, which is cut into the scene in steps.
    pub carve: Option<CarveStep>,
    /// Drawn into one of the pictures of [`crate::low_rez`], whose alpha is how
    /// much of the scene shows through.
    pub low_rez: bool,
}

impl MaterialState {
    pub fn from_emm(emm: Option<&EmmMaterial>) -> Self {
        let value = |name| emm_param(emm, name).unwrap_or(0.0);
        let on = |name| value(name) != 0.0;
        Self {
            blend: match (on("AlphaBlend"), value("AlphaBlendType") as i32) {
                (false, _) => Blend::Opaque,
                (true, 1) => Blend::Additive,
                (true, 2) => Blend::Subtract,
                (true, _) => Blend::Alpha,
            },
            cull_back: !(on("BackFace") || on("TwoSidedRender")),
            depth_test: !on("ZTestMask"),
            // Without the test Direct3D does not write either (`DepthEnable`).
            depth_write: !on("ZTestMask") && !on("ZWriteMask"),
            mirrored: false,
            fighter: false,
            carve: None,
            low_rez: false,
        }
    }

    /// The state of a material on such vertices, if it is neither mirrored nor on a fighter.
    pub(crate) fn on(source: VertexSource, emm: Option<&EmmMaterial>) -> Self {
        Self {
            low_rez: source == VertexSource::Vfx
                && ["LowRez", "LowRezSmoke"]
                    .iter()
                    .any(|name| emm_param(emm, name).unwrap_or(0.0) != 0.0),
            ..Self::from_emm(emm)
        }
    }

    pub(crate) fn blend_state(self) -> wgpu::BlendState {
        let color = |dst_factor, operation| {
            let color = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor,
                operation,
            };
            let kept = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            let alpha = match self.blend {
                // Leave the target's alpha alone.
                _ if !self.low_rez => kept,
                // The states 0x6210625, 0x2210225 and 0x2650265 of
                // `EmMaterial::BeginContext`.
                Blend::Alpha => wgpu::BlendComponent { dst_factor, ..kept },
                Blend::Subtract => color,
                _ => kept,
            };
            wgpu::BlendState { color, alpha }
        };
        match self.blend {
            Blend::Opaque => wgpu::BlendState::REPLACE,
            Blend::Alpha => color(
                wgpu::BlendFactor::OneMinusSrcAlpha,
                wgpu::BlendOperation::Add,
            ),
            Blend::Additive => color(wgpu::BlendFactor::One, wgpu::BlendOperation::Add),
            Blend::Subtract => color(
                wgpu::BlendFactor::One,
                wgpu::BlendOperation::ReverseSubtract,
            ),
        }
    }
}

/// Which scene glare parameter set is active for this draw
/// (`XG::Game::Common::Scene::GlareTarget`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlareTarget {
    /// MRT glare disabled (`GLARE_TARGET_NONE`, e.g. reflection pass).
    #[default]
    None,
    /// Stage and character draws (`GLARE_TARGET_STAGE`, `sp.glare` + `sp.glare_chara`).
    Stage,
    /// Particle, trace and `#EMO` VFX draws (`GLARE_TARGET_VFX`, `sp.glare_vfx`).
    Vfx,
}

/// The target of the glow factors beside `scene`, the one of the colour. `blend`
/// is `None` for shaders without `SV_Target1`, which leave the glow factors
/// alone. Their pipeline names the target all the same, since a pipeline has to
/// have the same targets as the pass.
fn glare_target(
    scene: wgpu::ColorTargetState,
    blend: Option<wgpu::BlendState>,
) -> wgpu::ColorTargetState {
    wgpu::ColorTargetState {
        write_mask: match blend {
            Some(_) => scene.write_mask,
            None => wgpu::ColorWrites::empty(),
        },
        blend,
        ..scene
    }
}

/// A translated technique with its pipelines.
pub struct GameTechnique {
    pub name: String,
    source: VertexSource,
    vs: Shader,
    ps: Shader,
    has_target1: bool,
    translated: Translated,
    module: wgpu::ShaderModule,
    attributes: Vec<wgpu::VertexAttribute>,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    pipelines: Mutex<HashMap<MaterialState, wgpu::RenderPipeline>>,
}

impl GameTechnique {
    fn lock_pipelines(&self) -> MutexGuard<'_, HashMap<MaterialState, wgpu::RenderPipeline>> {
        self.pipelines.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The pipeline for a material's state, built on first use.
    fn pipeline(&self, device: &wgpu::Device, state: MaterialState) -> wgpu::RenderPipeline {
        self.lock_pipelines()
            .entry(state)
            .or_insert_with(|| self.build_pipeline(device, state))
            .clone()
    }

    fn build_pipeline(&self, device: &wgpu::Device, state: MaterialState) -> wgpu::RenderPipeline {
        let write_mask = match state.carve {
            None | Some(CarveStep::Paint) => wgpu::ColorWrites::ALL,
            Some(_) => wgpu::ColorWrites::empty(),
        };
        let target0 = wgpu::ColorTargetState {
            format: self.color_format,
            blend: Some(state.blend_state()),
            write_mask,
        };
        let targets_single = [Some(target0.clone())];
        // `EmMaterial::BeginContext` (`setBlendPair`) gives the scene and the
        // glow factors the same blending, except on fighters.
        let glare_blend = if state.fighter {
            wgpu::BlendState::REPLACE
        } else {
            state.blend_state()
        };
        let targets_mrt = [
            Some(target0.clone()),
            Some(glare_target(
                target0,
                self.has_target1.then_some(glare_blend),
            )),
        ];
        let targets: &[Option<wgpu::ColorTargetState>] = if state.mirrored {
            &targets_single
        } else {
            &targets_mrt
        };
        let (stencil, depth_compare, depth_write) = match state.carve {
            Some(step) => step.state(state),
            None => (
                self.stencil_state(),
                if state.depth_test {
                    wgpu::CompareFunction::LessEqual
                } else {
                    wgpu::CompareFunction::Always
                },
                state.depth_write,
            ),
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&self.name),
            layout: Some(&self.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &self.module,
                entry_point: Some(self.translated.vertex_entry),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: self.source.stride(),
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &self.attributes,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(self.translated.fragment_entry),
                targets,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // Direct3D's default winding.
                front_face: if state.mirrored {
                    wgpu::FrontFace::Ccw
                } else {
                    wgpu::FrontFace::Cw
                },
                cull_mode: match state.carve {
                    Some(step) => step.cull_mode(state),
                    None => state.cull_back.then_some(wgpu::Face::Back),
                },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.depth_format,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(depth_compare),
                stencil,
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn stencil_state(&self) -> wgpu::StencilState {
        if self.source != VertexSource::Skinned || !self.depth_format.has_stencil_aspect() {
            return wgpu::StencilState::default();
        }
        // `SceneMaskStencilApplyingMCbFunctor` (`m_chara == true`):
        // tag fighter pixels with bit `0x80` so stage SSPL skips them. The bits below are for
        // `chara_edge.rs`.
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
    }

    pub fn bindings(&self) -> &[wgsl::ResourceBinding] {
        &self.translated.bindings
    }

    /// The reflected constant buffer behind a uniform binding.
    fn cbuffer(&self, b: &wgsl::ResourceBinding) -> Option<&ConstantBuffer> {
        let shader = if b.stage == Stage::Vertex {
            &self.vs
        } else {
            &self.ps
        };
        shader.cbuffer_at_slot(b.register)
    }
}

/// A technique before anything is made of it on the graphics card.
pub(crate) struct LoadedTechnique {
    pub name: String,
    /// What the shaders say about themselves; their code is in `translated`.
    pub vs: Shader,
    pub ps: Shader,
    pub translated: Translated,
}

type NewTranslation = (WgslKey, SavedEntry);

struct Built {
    technique: Result<GameTechnique, String>,
    new_translation: Option<NewTranslation>,
}

/// Does `work` for each item, on all processor cores where there are threads, and calls
/// `meanwhile` over and over. The results are in the order of the items.
fn in_parallel<T: wgpu::WasmNotSync, R: wgpu::WasmNotSend>(
    items: &[T],
    work: impl Fn(&T) -> R + wgpu::WasmNotSync,
    meanwhile: &mut dyn FnMut(),
) -> Vec<R> {
    #[cfg(target_arch = "wasm32")]
    return (items.iter())
        .map(|item| {
            meanwhile();
            work(item)
        })
        .collect();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let next = AtomicUsize::new(0);
        let work = || {
            let mut done = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else {
                    return done;
                };
                done.push((i, work(item)));
            }
        };
        std::thread::scope(|scope| {
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let workers: Vec<_> = (0..threads.min(items.len()))
                .map(|_| scope.spawn(work))
                .collect();
            while workers.iter().any(|w| !w.is_finished()) {
                meanwhile();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let mut done = Vec::new();
            for worker in workers {
                match worker.join() {
                    Ok(part) => done.extend(part),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            done.sort_by_key(|(i, _)| *i);
            done.into_iter().map(|(_, result)| result).collect()
        })
    }
}

/// The game's shader library plus every technique translated so far.
pub struct GameShaderCache {
    archive: Arc<ShaderArchive>,
    wgsl: WgslCache,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    techniques: HashMap<(String, VertexSource), Option<Arc<GameTechnique>>>,
}

impl GameShaderCache {
    /// `wgsl` holds translations saved by an earlier run (or nothing).
    pub fn new(
        archive: Arc<ShaderArchive>,
        wgsl: WgslCache,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            archive,
            wgsl,
            color_format,
            depth_format,
            techniques: HashMap::new(),
        }
    }

    /// The translations, to save for the next run.
    pub fn wgsl_cache(&mut self) -> &mut WgslCache {
        &mut self.wgsl
    }

    /// The technique a material names, translated and compiled on first use.
    /// `None` when the game has no such technique or it cannot run here; the
    /// caller then draws with the engine's own shader.
    pub fn technique(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        source: VertexSource,
    ) -> Option<Arc<GameTechnique>> {
        let key = (name.to_ascii_uppercase(), source);
        if let Some(t) = self.techniques.get(&key) {
            return t.clone();
        }
        let built = self.build(device, name, source);
        self.keep(key, built)
    }

    fn keep(&mut self, key: (String, VertexSource), built: Built) -> Option<Arc<GameTechnique>> {
        if let Some((key, translated)) = built.new_translation {
            self.wgsl.insert(key, translated);
        }
        let name = &key.0;
        let technique = match built.technique {
            Ok(t) => {
                log::debug!("Game shader {name}: ready");
                Some(Arc::new(t))
            }
            Err(e) => {
                log::warn!("Game shader {name}: using the engine shader ({e})");
                None
            }
        };
        self.techniques.insert(key, technique.clone());
        technique
    }

    /// Whether this was made with the same shaders of the game.
    pub fn is_of(&self, archive: &Arc<ShaderArchive>) -> bool {
        Arc::ptr_eq(&self.archive, archive) || self.archive == *archive
    }

    /// Gets everything ready that these draws take, which is slow the first time: the technique
    /// that a material names, on such vertices, with a pipeline for such a state. Works on all
    /// processor cores, and calls `meanwhile` over and over.
    pub fn warm_up<'a>(
        &mut self,
        device: &wgpu::Device,
        draws: impl IntoIterator<Item = (&'a str, VertexSource, MaterialState)>,
        meanwhile: &mut dyn FnMut(),
    ) {
        let mut seen = HashSet::new();
        let draws: Vec<_> = (draws.into_iter())
            .map(|(name, source, state)| ((name.to_ascii_uppercase(), source), state))
            .filter(|draw| seen.insert(draw.clone()))
            .collect();

        let mut seen = HashSet::new();
        let missing: Vec<_> = (draws.iter().map(|(key, _)| key))
            .filter(|key| !self.techniques.contains_key(key) && seen.insert(*key))
            .collect();
        let built = in_parallel(
            &missing,
            |(name, source)| self.build(device, name, *source),
            meanwhile,
        );
        for (key, built) in missing.into_iter().zip(built) {
            self.keep(key.clone(), built);
        }

        let pipelines: Vec<_> = (draws.iter())
            .filter_map(|(key, state)| Some((self.techniques.get(key)?.as_ref()?, *state)))
            .filter(|(technique, state)| !technique.lock_pipelines().contains_key(state))
            .collect();
        // The graphics driver compiles here.
        let built = in_parallel(
            &pipelines,
            |(technique, state)| technique.build_pipeline(device, *state),
            meanwhile,
        );
        for ((technique, state), pipeline) in pipelines.into_iter().zip(built) {
            technique.lock_pipelines().insert(state, pipeline);
        }
    }

    /// A technique of `data.cpk`, or else one that the game has built in, and its translation if
    /// that is not in the cache.
    fn load(&self, name: &str) -> (Result<LoadedTechnique, String>, Option<NewTranslation>) {
        let Some(t) = self.archive.technique(name) else {
            let technique = builtin_shader::technique(name);
            return (technique.ok_or_else(|| "no such technique".into()), None);
        };
        let (vs, ps) = match self.archive.technique_shaders(t) {
            Ok(shaders) => shaders,
            Err(e) => return (Err(e.to_string()), None),
        };
        let opts = wgsl::Options {
            color_targets: 2,
            min_cbuffer_rows: vec![(PALETTE_CBUFFER.to_owned(), PALETTE_BONES * 3)],
            linearize_target0: self.color_format.remove_srgb_suffix() != self.color_format,
            unwritten: vec![("TEXCOORD".to_owned(), 2, SKY_LAYER_WEIGHTS)],
        };
        let bytecode = |name, ext| self.archive.bytecode(name, ext).unwrap_or_default();
        let key = WgslKey::new(
            bytecode(&t.vertex_shader, "xvu"),
            bytecode(&t.pixel_shader, "xpu"),
            &opts,
        );
        let (translated, new) = match self.wgsl.get(key) {
            Some(saved) => (saved, None),
            None => {
                let translated = wgsl::translate_pair(&vs, &ps, &opts)
                    .map_err(|e| e.to_string())
                    .and_then(|t| validate(&t.source).map(|()| t));
                let new = (key, SavedEntry::new(&translated));
                (translated, Some(new))
            }
        };
        let name = t.name.clone();
        let loaded = translated.map(|translated| LoadedTechnique {
            name,
            vs,
            ps,
            translated,
        });
        (loaded, new)
    }

    fn build(&self, device: &wgpu::Device, name: &str, source: VertexSource) -> Built {
        let (loaded, new_translation) = self.load(name);
        Built {
            technique: loaded.and_then(|loaded| self.compile(device, loaded, source)),
            new_translation,
        }
    }

    fn compile(
        &self,
        device: &wgpu::Device,
        loaded: LoadedTechnique,
        source: VertexSource,
    ) -> Result<GameTechnique, String> {
        let LoadedTechnique {
            name,
            vs,
            ps,
            translated,
        } = loaded;

        // Vertex layout: every input must come from the engine's vertex.
        let mut attributes = Vec::new();
        for input in &translated.vertex_inputs {
            let (offset, format) = source
                .attribute(
                    &input.semantic,
                    input.semantic_index,
                    input.components,
                    input.component_type,
                )
                .ok_or_else(|| {
                    format!(
                        "vertex input {}{} not available",
                        input.semantic, input.semantic_index
                    )
                })?;
            attributes.push(wgpu::VertexAttribute {
                format,
                offset,
                shader_location: input.location,
            });
        }
        for b in &translated.bindings {
            if let ResourceKind::Texture { dim, sample } = &b.kind
                && !matches!(
                    (dim, sample),
                    (TextureDim::D2 | TextureDim::Cube, TextureSample::Float)
                        | (TextureDim::D2, TextureSample::Depth)
                )
            {
                return Err(format!("texture t{} has an unsupported type", b.register));
            }
        }

        let entries: Vec<wgpu::BindGroupLayoutEntry> =
            translated.bindings.iter().map(layout_entry).collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game-shader-bgl"),
            entries: &entries,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&name),
            source: wgpu::ShaderSource::Wgsl(translated.source.as_str().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game-shader-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let has_target1 = ps.outputs.iter().any(|e| {
            (e.system_value == 64 || e.semantic.eq_ignore_ascii_case("SV_Target"))
                && e.semantic_index == 1
        });
        Ok(GameTechnique {
            name,
            source,
            vs,
            ps,
            has_target1,
            translated,
            module,
            attributes,
            layout,
            pipeline_layout,
            color_format: self.color_format,
            depth_format: self.depth_format,
            pipelines: Mutex::new(HashMap::new()),
        })
    }
}

fn layout_entry(b: &wgsl::ResourceBinding) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: b.binding,
        visibility: if b.stage == Stage::Vertex {
            wgpu::ShaderStages::VERTEX
        } else {
            wgpu::ShaderStages::FRAGMENT
        },
        ty: match &b.kind {
            ResourceKind::Uniform { .. } => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            ResourceKind::Texture { dim, sample } => wgpu::BindingType::Texture {
                sample_type: match sample {
                    TextureSample::Float => wgpu::TextureSampleType::Float { filterable: true },
                    TextureSample::Depth => wgpu::TextureSampleType::Depth,
                    TextureSample::Sint => wgpu::TextureSampleType::Sint,
                    TextureSample::Uint => wgpu::TextureSampleType::Uint,
                },
                view_dimension: match dim {
                    TextureDim::D1 => wgpu::TextureViewDimension::D1,
                    TextureDim::D2 => wgpu::TextureViewDimension::D2,
                    TextureDim::D2Array => wgpu::TextureViewDimension::D2Array,
                    TextureDim::D3 => wgpu::TextureViewDimension::D3,
                    TextureDim::Cube => wgpu::TextureViewDimension::Cube,
                    TextureDim::CubeArray => wgpu::TextureViewDimension::CubeArray,
                },
                multisampled: false,
            },
            ResourceKind::Sampler { comparison } => wgpu::BindingType::Sampler(if *comparison {
                wgpu::SamplerBindingType::Comparison
            } else {
                wgpu::SamplerBindingType::Filtering
            }),
        },
        count: None,
    }
}

/// Checks translated WGSL with the same front end wgpu uses, so a bad
/// translation falls back instead of failing pipeline creation.
fn validate(source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.message().to_owned())?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .map_err(|e| e.as_inner().to_string())?;
    Ok(())
}

/// Textures that do not come from the material: the shadow map, and a
/// stand-in for a missing cubemap.
pub struct SceneTextures {
    shadow: ShadowMap,
    /// A 1x1 mid-grey environment cubemap.
    cube: wgpu::TextureView,
    linear_sampler: wgpu::Sampler,
    /// A 1x1 transparent image, for [`StageTextureRole::Refraction`].
    pub(crate) empty: wgpu::TextureView,
}

impl SceneTextures {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, shadow: &ShadowMap) -> Self {
        let grey = texture::plain([128, 128, 128, 255]);
        let empty = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("empty"),
                size: wgpu::Extent3d::default(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            empty,
            shadow: shadow.clone(),
            cube: texture::upload_cube(device, queue, &vec![grey; 6]),
            linear_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("game-linear-sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
        }
    }
}

/// Per-draw animated overrides from `#EMA` material motion (`EmMaterialValue`)
/// or `#ECF` / VFX object fade.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MaterialAnimOverrides {
    pub colors: [Option<[f32; 4]>; 4],
    pub uv_scrolls: [Option<[f32; 2]>; 4],
}

/// Active `#ECF` color fade state (`EmShaderContext::m_fade_color`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FadeColors {
    /// `g_vFadeMulti_PS` (`xyz` = multiply/blend color, `w` = blend parameter).
    pub multi: Vec4,
    /// `g_vFadeRim_PS`.
    pub rim: Vec4,
    /// `g_vFadeAdd_PS`.
    pub add: Vec4,
}

impl Default for FadeColors {
    fn default() -> Self {
        Self {
            multi: Vec4::new(1.0, 1.0, 1.0, 0.0),
            rim: Vec4::ZERO,
            add: Vec4::ZERO,
        }
    }
}

/// The material inputs of one draw.
#[derive(Debug, Clone, Default)]
pub struct DrawMaterial {
    pub emm: Option<EmmMaterial>,
    /// UV repeat of texture slots 0-3 (`EmdTextureDef`); empty means 1.
    pub tiles: Vec<[f32; 2]>,
    /// See [`MaterialState::mirrored`].
    pub mirrored: bool,
    /// See [`MaterialState::fighter`].
    pub fighter: bool,
    /// Colours of the player's choice, instead of those of the toon ramp.
    pub tint: Option<toki_formats::chara::Tint>,
    /// Animated `.mat.ema` color/UV overrides.
    pub anim: MaterialAnimOverrides,
    /// Which marks of a beating show, on the materials of a fighter that have
    /// some. Set by [`GameDraw::set_battle_damage`].
    pub battle_damage: Option<[bool; 2]>,
}

/// Whether the toon shader `name` paints scuffs and blood
/// (`Chara::FindStainTechniques`, `0x1402896b0`). Red and green of its DATA
/// map say where, `MatCol1` and `MatCol2` in which colours, and red and green
/// of `MatCol3` how much of each.
fn has_battle_damage(name: &str) -> bool {
    let is_stained = [["TOON", "STAIN"], ["TOON", "STN"], ["TN", "STN"]]
        .iter()
        .any(|parts| parts.iter().all(|part| name.contains(part)));
    is_stained && !name.contains("STAIN1") && !name.contains("STN1")
}

/// A draw that uses a translated game technique.
pub struct GameDraw {
    pub pipeline: wgpu::RenderPipeline,
    pub bind_group: wgpu::BindGroup,
    technique: Arc<GameTechnique>,
    material: DrawMaterial,
    /// Constant buffers with material values.
    own: Vec<CbufferSlot>,
    /// What is bound, if the shadow map is part of it.
    bound: Vec<(u32, Bound)>,
}

/// What is bound at a place of a [`GameDraw`]. Clones share it.
#[derive(Clone)]
enum Bound {
    Buffer(wgpu::Buffer),
    Texture(wgpu::TextureView),
    Sampler(wgpu::Sampler),
    ShadowMap,
}

fn bind(
    device: &wgpu::Device,
    technique: &GameTechnique,
    bound: &[(u32, Bound)],
    shadow_map: &wgpu::TextureView,
) -> wgpu::BindGroup {
    let entries: Vec<_> = (bound.iter())
        .map(|(binding, bound)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: match bound {
                Bound::Buffer(buffer) => buffer.as_entire_binding(),
                Bound::Texture(view) => wgpu::BindingResource::TextureView(view),
                Bound::Sampler(sampler) => wgpu::BindingResource::Sampler(sampler),
                Bound::ShadowMap => wgpu::BindingResource::TextureView(shadow_map),
            },
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("game-shader-bg"),
        layout: &technique.layout,
        entries: &entries,
    })
}

/// A constant buffer: which binding of its technique it backs, and what it holds.
struct CbufferSlot {
    binding: usize,
    buffer: wgpu::Buffer,
    /// Last bytes uploaded, to skip writes when nothing changed.
    contents: Vec<u8>,
    /// The buffer with only its material values filled in, and the lighting
    /// they were worked out with. Those rarely change; the rest does.
    material: Option<(SceneLighting, Vec<u8>)>,
}

impl CbufferSlot {
    fn new(device: &wgpu::Device, binding: usize, size: u32) -> Self {
        Self {
            binding,
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("game-shader-cbuffer"),
                size: u64::from(size),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            contents: Vec::new(),
            material: None,
        }
    }

    fn update(
        &mut self,
        queue: &wgpu::Queue,
        technique: &GameTechnique,
        frame: &FrameConstants,
        material: Option<&DrawMaterial>,
    ) {
        let b = &technique.bindings()[self.binding];
        let (Some(cb), ResourceKind::Uniform { size }) = (technique.cbuffer(b), &b.kind) else {
            return;
        };
        let size = *size as usize;
        let mut bytes = match (material, &self.material) {
            (None, _) => default_bytes(cb, size),
            (Some(_), Some((lighting, bytes))) if lighting == frame.lighting => bytes.clone(),
            (Some(m), _) => {
                let mut bytes = default_bytes(cb, size);
                fill_material_values(cb, &mut bytes, frame, m);
                self.material = Some((*frame.lighting, bytes.clone()));
                bytes
            }
        };
        fill_frame_values(cb, &mut bytes, frame, material);
        if bytes != self.contents {
            queue.write_buffer(&self.buffer, 0, &bytes);
            self.contents = bytes;
        }
    }
}

/// Constant buffers without material values, shared by every game-shader
/// draw of one model. The same reflected name and size has the same layout.
#[derive(Default)]
pub struct SharedCbuffers {
    slots: Vec<(Arc<GameTechnique>, CbufferSlot)>,
    by_key: HashMap<(String, u32), usize>,
}

impl SharedCbuffers {
    /// Refills the shared buffers for this frame.
    pub fn update(&mut self, queue: &wgpu::Queue, frame: &FrameConstants) {
        for (technique, slot) in &mut self.slots {
            slot.update(queue, technique, frame, None);
        }
    }
}

impl GameDraw {
    /// Binds a technique for one material. `texture` and `sampler` pick the
    /// caller's resources by the shader's name for them; the shadow map and a
    /// missing cubemap come from `scene`. `None` when the caller has no
    /// texture for one of the slots.
    pub fn new<'a>(
        device: &wgpu::Device,
        technique: Arc<GameTechnique>,
        material: DrawMaterial,
        shared: &mut SharedCbuffers,
        scene: &'a SceneTextures,
        mut texture: impl FnMut(&wgsl::ResourceBinding) -> Option<&'a wgpu::TextureView>,
        sampler: impl Fn(&wgsl::ResourceBinding) -> Option<&'a wgpu::Sampler>,
    ) -> Option<Self> {
        // Textures first: a missing one gives up before any buffer is made.
        let mut views: Vec<Option<Bound>> = Vec::new();
        for b in technique.bindings() {
            views.push(match &b.kind {
                ResourceKind::Uniform { .. } => None,
                ResourceKind::Texture {
                    sample: TextureSample::Depth,
                    ..
                } => Some(Bound::ShadowMap),
                ResourceKind::Texture {
                    dim: TextureDim::Cube,
                    ..
                } => Some(Bound::Texture(texture(b).unwrap_or(&scene.cube).clone())),
                ResourceKind::Texture { .. } => Some(Bound::Texture(texture(b)?.clone())),
                ResourceKind::Sampler { comparison: true } => {
                    Some(Bound::Sampler(scene.shadow.sampler.clone()))
                }
                ResourceKind::Sampler { .. } => Some(Bound::Sampler(
                    sampler(b).unwrap_or(&scene.linear_sampler).clone(),
                )),
            });
        }

        enum Slot {
            Shared(usize),
            Own(usize),
        }
        let mut own: Vec<CbufferSlot> = Vec::new();
        let mut slots: Vec<Option<Slot>> = Vec::new();
        for (i, b) in technique.bindings().iter().enumerate() {
            let ResourceKind::Uniform { size } = b.kind else {
                slots.push(None);
                continue;
            };
            slots.push(Some(match technique.cbuffer(b) {
                Some(cb) if !is_material_cbuffer(cb) && !has_tint(cb, &material) => {
                    let index =
                        *shared
                            .by_key
                            .entry((cb.name.clone(), size))
                            .or_insert_with(|| {
                                shared
                                    .slots
                                    .push((technique.clone(), CbufferSlot::new(device, i, size)));
                                shared.slots.len() - 1
                            });
                    Slot::Shared(index)
                }
                _ => {
                    own.push(CbufferSlot::new(device, i, size));
                    Slot::Own(own.len() - 1)
                }
            }));
        }

        let mut bound: Vec<(u32, Bound)> = technique
            .bindings()
            .iter()
            .zip(views)
            .zip(&slots)
            .filter_map(|((b, view), slot)| {
                let bound = match slot {
                    Some(Slot::Shared(i)) => Bound::Buffer(shared.slots[*i].1.buffer.clone()),
                    Some(Slot::Own(i)) => Bound::Buffer(own[*i].buffer.clone()),
                    None => view?,
                };
                Some((b.binding, bound))
            })
            .collect();
        let bind_group = bind(device, &technique, &bound, &scene.shadow.view());
        if !(bound.iter()).any(|(_, bound)| matches!(bound, Bound::ShadowMap)) {
            bound.clear();
        }
        let state = MaterialState {
            mirrored: material.mirrored,
            fighter: material.fighter,
            ..MaterialState::on(technique.source, material.emm.as_ref())
        };
        Some(Self {
            pipeline: technique.pipeline(device, state),
            bind_group,
            material: DrawMaterial {
                battle_damage: (material.fighter && has_battle_damage(&technique.name))
                    .then_some([false; 2]),
                ..material
            },
            technique,
            own,
            bound,
        })
    }

    /// Reads this shadow map from now on, if it reads one.
    pub(crate) fn bind_shadow(&mut self, device: &wgpu::Device, map: &wgpu::TextureView) {
        if !self.bound.is_empty() {
            self.bind_group = bind(device, &self.technique, &self.bound, map);
        }
    }

    /// The pipelines that draw this as a crater, in the order of [`CarveStep::ALL`].
    pub fn carve_pipelines(&self, device: &wgpu::Device) -> [wgpu::RenderPipeline; 4] {
        let state = MaterialState::on(self.technique.source, self.material.emm.as_ref());
        CarveStep::ALL.map(|step| {
            let carve = Some(step);
            (self.technique).pipeline(device, MaterialState { carve, ..state })
        })
    }

    /// The name of the material, or nothing without one.
    pub fn material_name(&self) -> &str {
        self.material.emm.as_ref().map_or("", |m| &m.name)
    }

    /// Refills the buffers with material values for this frame.
    pub fn update(&mut self, queue: &wgpu::Queue, frame: &FrameConstants) {
        for slot in &mut self.own {
            slot.update(queue, &self.technique, frame, Some(&self.material));
        }
    }

    /// Shows or hides the marks of a beating (`Chara::vf91`, `0x140283c30`), if
    /// the material has any.
    pub fn set_battle_damage(&mut self, marks: [bool; 2]) {
        if (self.material.battle_damage).is_some_and(|shown| shown != marks) {
            self.material.battle_damage = Some(marks);
            for slot in &mut self.own {
                slot.material = None;
            }
        }
    }

    /// Updates animated `.mat.ema` color/UV overrides on this draw and invalidates
    /// cached material cbuffer bytes if changed.
    pub fn set_anim_overrides(&mut self, anim: MaterialAnimOverrides) {
        if self.material.anim != anim {
            self.material.anim = anim;
            for slot in &mut self.own {
                slot.material = None;
            }
        }
    }
}

/// Per-frame inputs shared by every game-shader draw of one model.
pub struct FrameConstants<'a> {
    pub view: Mat4,
    pub projection: Mat4,
    pub model: Mat4,
    /// Camera position in world space.
    pub eye: Vec3,
    pub shadow: &'a ShadowFrame,
    pub lighting: &'a SceneLighting,
    /// The light and ambient of this model's group (fighters or stage), with
    /// the light's direction in world space.
    pub light: KeyLight,
    pub hemisphere: HemisphereLight,
    /// Seconds of stage time; drives texture scrolling.
    pub time: f32,
    /// Effect elapsed time (`g_ElapsedTime_VS/PS`, set by `Trace::vf02` and VFX `Object`).
    pub elapsed_time: f32,
    /// Colour of an effect object (`g_vColor13_PS`, PS `c0x6b`, `Vfx::Object::vf02`).
    pub object_color: Vec4,
    /// Active `#ECF` color fade (`g_vFadeMulti/Rim/Add_PS`).
    pub fade: FadeColors,
    /// Active character sub-buffer / BAC Type `0x17` state (`g_mWV_VS_padding`,
    /// `g_vColor4_PS`, `g_vParam8_PS..10_PS`).
    pub sub_buffer: CharaSubBufferParams,
    /// Per-character DynToon point light (`g_vColor0..2_PS`, `g_vParam3..5_PS`).
    pub dyn_toon: CharaDynToonLight,
    /// Which MRT glare parameters (`g_vTone_PS`) and enable gate apply.
    pub glare_target: GlareTarget,
    pub screen: (u32, u32),
    /// Bone palette; empty for unskinned models.
    pub skin: &'a [Mat4],
    /// Values that replace what the engine would fill in, by variable
    /// name; for experiments (`toki-snap --set`), empty in the game.
    pub overrides: &'a [(String, Vec<f32>)],
}

/// Rows of a matrix in the game's layout (`dot(row, v)`), i.e. the rows of
/// a column-vector matrix.
fn rows(m: Mat4, count: usize) -> Vec<f32> {
    (0..count).flat_map(|r| m.row(r).to_array()).collect()
}

fn emm_param(emm: Option<&EmmMaterial>, name: &str) -> Option<f32> {
    emm.and_then(|m| m.param(name)).map(|p| p.as_f32())
}

/// Material parameters by name, over their defaults.
fn emm_values<const N: usize>(
    emm: Option<&EmmMaterial>,
    names: [&str; N],
    default: [f32; N],
) -> [f32; N] {
    std::array::from_fn(|i| emm_param(emm, names[i]).unwrap_or(default[i]))
}

/// The same for numbered parameters such as `MatCol0R`.
fn emm_indexed<const N: usize>(
    emm: Option<&EmmMaterial>,
    prefix: &str,
    index: &str,
    suffixes: [&str; N],
    default: [f32; N],
) -> [f32; N] {
    std::array::from_fn(|i| {
        emm_param(emm, &format!("{prefix}{index}{}", suffixes[i])).unwrap_or(default[i])
    })
}

/// A light or ambient colour times a material colour, `w = 1`
/// (`LightMaterialColor` and the `MatAmb` drivers).
fn tinted(color: Vec4, emm: Option<&EmmMaterial>, names: [&str; 3]) -> Option<Vec<f32>> {
    let material = Vec3::from(emm_values(emm, names, [1.0; 3]));
    Some(
        (color.truncate() * material)
            .extend(1.0)
            .to_array()
            .to_vec(),
    )
}

const MAT_DIF: [&str; 3] = ["MatDifR", "MatDifG", "MatDifB"];
const MAT_SPC: [&str; 3] = ["MatSpcR", "MatSpcG", "MatSpcB"];
const MAT_AMB: [&str; 3] = ["MatAmbR", "MatAmbG", "MatAmbB"];

/// The name without its stage suffix: the same drivers feed `_VS` and `_PS` copies.
fn base_name(name: &str) -> &str {
    name.strip_suffix("_VS")
        .or_else(|| name.strip_suffix("_PS"))
        .unwrap_or(name)
}

/// Whether [`material_value`] fills this variable.
fn is_material_variable(name: &str) -> bool {
    let base = base_name(name);
    base.starts_with("g_Material")
        || base.starts_with("g_TexScroll")
        || base.starts_with("g_vTexTile")
        || base.starts_with("g_bVersatile")
        || matches!(
            base,
            "g_vLightDif0"
                | "g_vLightSpc0"
                | "g_vAmbUni"
                | "g_vHemiA"
                | "g_vHemiB"
                | "g_vHemiC"
                | "g_vSpecular"
                | "g_vRim"
                | "g_Reflection"
                | "g_vAlphaTest"
                | "g_AlphaFade"
                | "g_Incidence"
                | "g_Gradient"
                | "g_GlareCoeff"
                | "g_ElapsedTime"
                | "g_bOutputGlareMRT"
        )
}

/// Variables that depend on the draw's material (`EmShaderDriverParam.cpp`).
fn material_value(name: &str, frame: &FrameConstants, material: &DrawMaterial) -> Option<Vec<f32>> {
    let emm = material.emm.as_ref();
    let base = base_name(name);
    let hemisphere = |i: usize| tinted(frame.hemisphere.coefficients()[i], emm, MAT_AMB);
    let tile = |i: usize| material.tiles.get(i).copied().unwrap_or([1.0; 2]);
    match base {
        "g_vLightDif0" => tinted(
            SceneLighting::light_color(frame.light.diffuse),
            emm,
            MAT_DIF,
        ),
        "g_vLightSpc0" => tinted(
            SceneLighting::light_color(frame.light.specular),
            emm,
            MAT_SPC,
        ),
        "g_vAmbUni" => tinted(
            SceneLighting::light_color(frame.hemisphere.middle),
            emm,
            MAT_AMB,
        ),
        "g_vHemiA" => hemisphere(0),
        "g_vHemiB" => hemisphere(1),
        "g_vHemiC" => hemisphere(2),
        "g_vSpecular" => Some(emm_values(emm, ["SpcCoeff", "SpcPower"], [1.0, 8.0]).to_vec()),
        "g_vRim" => Some(emm_values(emm, ["RimCoeff", "RimPower"], [0.0, 8.0]).to_vec()),
        "g_Reflection" => Some(
            emm_values(
                emm,
                ["ReflectCoeff", "ReflectFresnelBias", "ReflectFresnelCoeff"],
                [1.0, 0.0, 1.0],
            )
            .to_vec(),
        ),
        // The game sets the alpha test on the device; its Direct3D 11 shaders
        // discard below `x`. Zero passes everything.
        "g_vAlphaTest" => {
            let reference = emm_param(emm, "AlphaTest").unwrap_or(0.0).clamp(0.0, 255.0);
            Some(vec![reference.trunc() / 255.0, 0.0, 0.0, 0.0])
        }
        "g_vTexTile01" => Some([tile(0), tile(1)].concat()),
        "g_vTexTile23" => Some([tile(2), tile(3)].concat()),
        // VFX shader drivers (`EmShaderDriverParam.cpp`).
        "g_AlphaFade" => Some(emm_values(emm, ["FadeInit", "FadeSpeed"], [0.0, 0.0]).to_vec()),
        "g_Incidence" => Some(
            [
                emm_param(emm, "IncidencePower").unwrap_or(8.0),
                emm_param(emm, "IncidenceAlphaBias").unwrap_or(1.0),
                8.0,
                0.0,
            ]
            .to_vec(),
        ),
        "g_Gradient" => {
            Some(emm_values(emm, ["GradientInit", "GradientSpeed"], [0.0, 0.0]).to_vec())
        }
        "g_GlareCoeff" => Some(
            emm_values(
                emm,
                ["GlareColR", "GlareColG", "GlareColB", "GlareColA"],
                [1.0; 4],
            )
            .to_vec(),
        ),
        _ => {
            if let Some(index) = base.strip_prefix("g_TexScroll") {
                if let Ok(i) = index.parse::<usize>()
                    && let Some(ov) = material.anim.uv_scrolls.get(i).and_then(|v| *v)
                {
                    return Some(vec![ov[0], ov[1], 0.0, 0.0]);
                }
                return Some(emm_indexed(emm, "TexScrl", index, ["U", "V"], [0.0; 2]).to_vec());
            }
            if let Some(index) = base.strip_prefix("g_MaterialCol")
                && let Ok(i) = index.parse::<usize>()
                && let Some(ov) = material.anim.colors.get(i).and_then(|v| *v)
            {
                return Some(ov.to_vec());
            }
            for (prefix, emm_prefix, suffixes, default) in [
                ("g_MaterialCol", "MatCol", ["R", "G", "B", "A"], [1.0; 4]),
                (
                    "g_MaterialScale",
                    "MatScale",
                    ["X", "Y", "Z", "W"],
                    [1.0; 4],
                ),
                (
                    "g_MaterialOffset",
                    "MatOffset",
                    ["X", "Y", "Z", "W"],
                    [0.0, 0.0, 0.0, 1.0],
                ),
            ] {
                if let Some(index) = base.strip_prefix(prefix) {
                    let mut values = emm_indexed(emm, emm_prefix, index, suffixes, default);
                    if let Some(marks) = material.battle_damage
                        && base == "g_MaterialCol3"
                    {
                        [values[0], values[1]] = marks.map(|shown| f32::from(u8::from(shown)));
                    }
                    return Some(values.to_vec());
                }
            }
            None
        }
    }
}

/// The value the game would put in a constant-buffer variable that does not
/// depend on the material, as floats, or `None` to keep the shader's default.
fn variable_value(name: &str, frame: &FrameConstants) -> Option<Vec<f32>> {
    let lit = frame.lighting;
    let v4 = |v: Vec4| Some(v.to_array().to_vec());
    match base_name(name) {
        "g_mWVP" => Some(rows(frame.projection * frame.view * frame.model, 4)),
        "g_mWV" => Some(rows(frame.view * frame.model, 4)),
        // `CharaMaterialController::PreProfileSettingMaterialCallback`: `ToonFlags` bitmask and
        // the method of the colour customisation, 0 in every part of the created characters.
        "g_mWV_VS_padding" if !frame.skin.is_empty() => {
            let flags =
                frame.sub_buffer.toon_flags | crate::sub_buffer::toon_flags::FLAG_CUSTOM_COLOR;
            Some(vec![flags as f32, 0.0, 0.0, 0.0])
        }
        "g_mW" => Some(rows(frame.model, 4)),
        "g_mVP" => Some(rows(frame.projection * frame.view, 4)),
        "g_mV" => Some(rows(frame.view, 4)),
        "g_mP" => Some(rows(frame.projection, 4)),
        "g_mMatrixPalette" => Some(frame.skin.iter().flat_map(|m| rows(*m, 3)).collect()),
        // Both in object space: the shaders apply the world matrix themselves.
        "g_vLightVec0" => v4(frame.light.object_vector(frame.model).extend(0.0)),
        "g_vEyePos" => v4(frame
            .model
            .inverse()
            .transform_point3(frame.eye)
            .extend(1.0)),
        // The toon shaders subtract the world position from this to get the
        // view vector, so it has to be the camera (producer not found).
        "g_vUserFlag0" => v4(frame.eye.extend(1.0)),
        "g_vRimColor" => {
            let forward = frame.view.row(2).truncate();
            v4(lit.rim_light_parameter(frame.light.direction, forward))
        }
        "g_vScreen" => {
            let (w, h) = (frame.screen.0.max(1) as f32, frame.screen.1.max(1) as f32);
            Some(vec![w, h, 1.0 / w, 1.0 / h])
        }
        "g_SystemTime" => Some(vec![frame.time, 0.0, 0.0, 0.0]),
        "g_ElapsedTime" => Some(vec![frame.elapsed_time, 0.0, 0.0, 0.0]),
        "g_vScale" => Some(vec![1.0, 0.0, 0.0, 0.0]),
        // `EmShaderContext::SetMrtGlareEnable` writes PS c7 (`PS_MRT_GLARE`).
        "g_vTone" => {
            let param = match frame.glare_target {
                GlareTarget::Stage => &lit.glare.stage,
                GlareTarget::Vfx => &lit.glare.vfx,
                GlareTarget::None => return Some(vec![0.0, 0.0, 0.0, 1.0]),
            };
            v4(SceneLighting::glare_tone_parameter(param))
        }
        "g_vFog" => v4(lit.fog.parameter()),
        "g_vHeightFog" => v4(lit.height_fog.parameter(frame.eye.y)),
        "g_vFogMultiColor" => v4(lit.fog.multiply),
        "g_vFogAddColor" => v4(lit.fog.add),
        "g_mWLPB_SM" => Some(rows(frame.shadow.lookup(frame.model), 4)),
        "g_vShadowMap" => v4(frame.shadow.map),
        "g_vShadowColor" => v4(lit.shadow.color.into()),
        "g_vShadowParam" => v4(frame.shadow.fade),
        "g_vFadeMulti" => v4(frame.fade.multi),
        "g_vFadeRim" => v4(frame.fade.rim),
        "g_vFadeAdd" => v4(frame.fade.add),
        "g_vAltFadeMulti" => Some(vec![1.0; 4]),
        // DynToon dynamic point light (`DynToonLightInterface::ApplyShaderConstants`).
        "g_vColor0" => v4(frame.dyn_toon.diffuse),
        "g_vColor1" => v4(frame.dyn_toon.rim),
        "g_vColor2" => v4(frame.dyn_toon.specular),
        // Character sub-buffer / BAC Type 0x17 (`Scene::ApplyCharaSubBufferDrawParam`).
        "g_vColor4" if !frame.skin.is_empty() => v4(frame.sub_buffer.tint),
        // Water: how to read the scene depth, and the middle of the screen.
        // Fighter shaders use these two for other things.
        "g_vParam0" if frame.skin.is_empty() => {
            v4(crate::scene_depth::decode_parameter(frame.projection))
        }
        "g_vParam1" if frame.skin.is_empty() => Some(vec![0.5, 0.5, 0.0, 0.0]),
        // The ripples of enhanced water; plain water does not read it.
        "g_vParam3" if frame.skin.is_empty() => Some(crate::water_noise::RIPPLES.to_vec()),
        "g_vParam3" => Some(vec![
            frame.dyn_toon.base_alpha,
            frame.dyn_toon.blend_alpha,
            0.0,
            0.0,
        ]),
        "g_vParam4" => Some(vec![
            frame.dyn_toon.attenuation_start,
            frame.dyn_toon.attenuation_end,
            0.0,
            0.0,
        ]),
        // `Chara::ApplyLight` hands the shaders the light in the character's model space.
        "g_vParam5" => v4(frame.dyn_toon.object_position(frame.model)),
        // Automatic edge softness by distance (`DfdAaParam`, constant in the exe).
        "g_vParam7" => Some(vec![0.0, 20.0, 0.04, -0.1]),
        "g_vParam8" if !frame.skin.is_empty() => v4(frame.sub_buffer.fresnel),
        "g_vParam9" if !frame.skin.is_empty() => v4(frame.sub_buffer.slice),
        "g_vParam10" if !frame.skin.is_empty() => v4(frame.sub_buffer.skew_stripe),
        // Colour customisation off; [`tint_value`] turns it on.
        "g_vColor7" => Some(vec![0.0; 4]),
        "g_vColor8" | "g_vColor9" | "g_vColor10" | "g_vColor11" => Some(vec![0.0, 0.0, 0.0, 1.0]),
        // `Scene::PreRenderMain` uploads `sp.glare_chara` to PS c0x6a (`g_vColor12_PS`).
        "g_vColor12" => v4(Vec3::from(lit.glare.chara).extend(0.0)),
        "g_vColor13" => v4(frame.object_color),
        // `Scene::PreRenderMain` uploads the height fog's own colour to PS c0x6c.
        // Only the `*_MF` techniques read it.
        "g_vColor14" => v4(lit.height_fog.multiply),
        "g_vColor15" => v4(lit.height_fog.add),
        // Avoid dividing by zero where the shader quantises toon coordinates.
        "g_vParam11" => Some(vec![0.0, 0.0, 0.0, 1.0]),
        _ => None,
    }
}

/// Colour customisation (`CharaResourceBase::vf57`), for materials that have it.
fn tint_value(name: &str, material: Option<&DrawMaterial>) -> Option<[f32; 4]> {
    let tint = material?.tint.as_ref()?;
    match base_name(name).strip_prefix("g_vColor")?.parse().ok()? {
        7 => Some([1.0, 0.0, 0.0, 0.0]),
        i @ 8..=11usize => Some(tint[i - 8]),
        _ => None,
    }
}

/// Booleans the game sets in `cb_*_bool` buffers.
fn bool_value(name: &str, frame: &FrameConstants, material: Option<&DrawMaterial>) -> Option<bool> {
    match name {
        "g_bSkinning_VS" => Some(!frame.skin.is_empty()),
        // `EmMaterial::BeginContext`: enabled only when both the material has
        // `FLAG_GLARE` (`Glare != 0`) and the pass has `m_mrt_glare_enable`.
        "g_bOutputGlareMRT_PS" => Some(
            frame.glare_target != GlareTarget::None
                && material
                    .is_some_and(|m| emm_param(m.emm.as_ref(), "Glare").unwrap_or(0.0) != 0.0),
        ),
        "g_bFog_PS" => Some(frame.lighting.fog.enabled),
        _ => None,
    }
}

/// A constant buffer with the defaults stored in the shader.
fn default_bytes(cb: &ConstantBuffer, size: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; size];
    for v in &cb.variables {
        if let (Some(d), Some(dst)) = (&v.default, bytes.get_mut(v.offset as usize..)) {
            let n = d.len().min(dst.len());
            dst[..n].copy_from_slice(&d[..n]);
        }
    }
    bytes
}

/// Writes a variable's value, as much of it as the variable and buffer hold.
fn put(bytes: &mut [u8], v: &CbVariable, values: &[f32]) {
    let Some(dst) = bytes.get_mut(v.offset as usize..) else {
        return;
    };
    // The palette may run past its reflected size (it was resized).
    let limit = if v.name.starts_with("g_mMatrixPalette") {
        dst.len()
    } else {
        dst.len().min(v.size as usize)
    };
    for (dst, x) in dst[..limit].as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *dst = x.to_le_bytes();
    }
}

fn fill_material_values(
    cb: &ConstantBuffer,
    bytes: &mut [u8],
    frame: &FrameConstants,
    material: &DrawMaterial,
) {
    let emm = material.emm.as_ref();
    for v in cb.variables.iter().filter(|v| v.used) {
        if let Some(idx) = v
            .name
            .strip_prefix("g_bVersatile")
            .and_then(|s| s.strip_suffix("_VS"))
        {
            let on = emm_param(emm, &format!("VsFlag{idx}")).unwrap_or(0.0) != 0.0;
            if let Some(dst) = bytes.get_mut(v.offset as usize..v.offset as usize + 4) {
                dst.copy_from_slice(&u32::from(on).to_le_bytes());
            }
        } else if let Some(values) = material_value(&v.name, frame, material) {
            put(bytes, v, &values);
        }
    }
}

/// Fills everything but the material values. When `material` is `Some`,
/// variables the shader never reads keep their default, so they cause no
/// uploads; a shared buffer (`None`) needs them all, because another shader
/// may read them.
fn fill_frame_values(
    cb: &ConstantBuffer,
    bytes: &mut [u8],
    frame: &FrameConstants,
    material: Option<&DrawMaterial>,
) {
    let only_used = material.is_some();
    for v in cb.variables.iter().filter(|v| v.used || !only_used) {
        let overridden = frame.overrides.iter().find(|(n, _)| *n == v.name);
        if let Some((_, values)) = overridden {
            put(bytes, v, values);
        } else if let Some(values) = tint_value(&v.name, material) {
            put(bytes, v, &values);
        } else if let Some(b) = bool_value(&v.name, frame, material) {
            if let Some(dst) = bytes.get_mut(v.offset as usize..v.offset as usize + 4) {
                dst.copy_from_slice(&u32::from(b).to_le_bytes());
            }
        } else if let Some(values) = variable_value(&v.name, frame) {
            put(bytes, v, &values);
        }
    }
}

/// Whether the shader reads the colours of [`DrawMaterial::tint`] from a buffer.
fn has_tint(cb: &ConstantBuffer, material: &DrawMaterial) -> bool {
    let mut used = cb.variables.iter().filter(|v| v.used);
    used.any(|v| tint_value(&v.name, Some(material)).is_some())
}

/// Whether the shader reads values that go with the material from a constant buffer (so each
/// draw needs its own). The color fade is chosen for each material too.
fn is_material_cbuffer(cb: &ConstantBuffer) -> bool {
    cb.variables
        .iter()
        .any(|v| v.used && (is_material_variable(&v.name) || v.name.starts_with("g_vFade")))
}

/// Which character texture a translated shader's texture slot reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureRole {
    /// `Texture_ImageSampler<n>`: the submesh's nth texture. The toon shaders
    /// keep their paint / line map in slot 1, and the hair shaders a mask in
    /// slot 2 that scales the light, rim and specular.
    Slot(usize),
    /// The `.dyt.emb` toon ramp (`Texture_SamplerToon`, slot 4).
    Toon,
    /// Slot 14: shared DynToon point-light toon ramp (`data/lighting/cmn_toon/cmn.emb`),
    /// bound by `LightingInterface` (`Texture_ImageSamplerTemp14`).
    DynToonLight,
    /// Slot 15: the stage's environment toon texture (`SceneEnvToonManager`),
    /// looked up by world normal and added to the toon colour.
    EnvironmentToon,
    /// Anything else: a neutral white texture.
    White,
}

/// The `n` of `Texture_ImageSampler<n>` or `State_ImageSampler<n>`.
fn image_sampler_index(name: &str) -> Option<usize> {
    name.split_once("ImageSampler")?.1.parse().ok()
}

pub fn texture_role(name: Option<&str>, register: u32) -> TextureRole {
    let name = name.unwrap_or("");
    if name.ends_with("Temp14") || register == 14 {
        TextureRole::DynToonLight
    } else if name.contains("SamplerToon") || register == 4 {
        TextureRole::Toon
    } else if name.ends_with("Temp15") || register == 15 {
        TextureRole::EnvironmentToon
    } else if let Some(slot) = image_sampler_index(name) {
        TextureRole::Slot(slot)
    } else {
        TextureRole::White
    }
}

/// Which stage texture a slot reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageTextureRole {
    /// `Texture_ImageSampler<n>`: the submesh's nth texture.
    Slot(usize),
    /// `Texture_SamplerCubeMap`: the stage's environment cubemap.
    EnvironmentCube,
    /// `Texture_SamplerReflect`: the floor reflection.
    Reflection,
    /// `Texture_SamplerAlphaDepth`: the depth of the solid scene.
    SceneDepth,
    /// `Texture_SamplerProjectionMap`: the game's refraction image. Water
    /// reads only its alpha, where empty means no change.
    Refraction,
    /// `Texture_ImageSamplerTemp13`: the height map of enhanced water.
    WaterNoise,
}

/// `None` for textures the engine cannot provide, which leaves the draw to the engine's shader.
pub fn stage_texture_role(name: Option<&str>) -> Option<StageTextureRole> {
    let name = name?;
    if name.ends_with("SamplerCubeMap") {
        return Some(StageTextureRole::EnvironmentCube);
    }
    if name.ends_with("SamplerReflect") {
        return Some(StageTextureRole::Reflection);
    }
    if name.ends_with("SamplerAlphaDepth") {
        return Some(StageTextureRole::SceneDepth);
    }
    if name.ends_with("SamplerProjectionMap") {
        return Some(StageTextureRole::Refraction);
    }
    if name.ends_with("SamplerTemp13") {
        return Some(StageTextureRole::WaterNoise);
    }
    image_sampler_index(name).map(StageTextureRole::Slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::emb::EmmParam;

    #[test]
    fn parallel_results_keep_their_order() {
        let items: Vec<u32> = (0..100).collect();
        let doubled = in_parallel(&items, |i| i * 2, &mut || {});
        assert!(doubled.iter().zip(&items).all(|(d, i)| *d == i * 2));
        assert_eq!(doubled.len(), items.len());
        assert!(in_parallel(&[], |i: &u32| *i, &mut || {}).is_empty());
    }

    #[test]
    fn low_resolution_pictures_keep_how_much_of_the_scene_shows() {
        use wgpu::BlendFactor::{One, OneMinusSrcAlpha, Zero};
        let alpha = |blend, low_rez| {
            let state = MaterialState {
                blend,
                low_rez,
                ..MaterialState::from_emm(None)
            };
            let alpha = state.blend_state().alpha;
            (alpha.src_factor, alpha.dst_factor)
        };
        assert_eq!(alpha(Blend::Alpha, true), (Zero, OneMinusSrcAlpha));
        assert_eq!(alpha(Blend::Additive, true), (Zero, One));
        for blend in [Blend::Alpha, Blend::Additive, Blend::Subtract] {
            assert_eq!(alpha(blend, false), (Zero, One));
        }
    }

    #[test]
    fn shaders_without_glow_name_its_target_but_leave_it_alone() {
        let scene = wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba8Unorm,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let without = glare_target(scene.clone(), None);
        assert_eq!(without.format, scene.format);
        assert_eq!(without.write_mask, wgpu::ColorWrites::empty());
        assert_eq!(without.blend, None);
        let glows = glare_target(scene.clone(), scene.blend);
        assert_eq!(glows, scene);
    }

    fn var(name: &str, offset: u32, size: u32) -> CbVariable {
        CbVariable {
            name: name.into(),
            offset,
            size,
            used: true,
            default: None,
        }
    }

    fn cbuffer(variables: Vec<CbVariable>) -> ConstantBuffer {
        let size = variables
            .iter()
            .map(|v| v.offset + v.size)
            .max()
            .unwrap_or(0);
        ConstantBuffer {
            name: "cb".into(),
            size,
            variables,
        }
    }

    fn material(params: &[(&str, f32)]) -> DrawMaterial {
        DrawMaterial {
            emm: Some(EmmMaterial {
                name: "m".into(),
                shader: "TOON_UNIF_STAIN3_DFD".into(),
                params: params
                    .iter()
                    .map(|(name, value)| EmmParam {
                        name: (*name).into(),
                        ty: 0,
                        raw: value.to_bits(),
                    })
                    .collect(),
            }),
            tiles: Vec::new(),
            mirrored: false,
            fighter: false,
            tint: None,
            anim: MaterialAnimOverrides::default(),
            battle_damage: None,
        }
    }

    const SHADOW: ShadowFrame = ShadowFrame {
        view_proj: Mat4::IDENTITY,
        map: Vec4::ZERO,
        fade: Vec4::ZERO,
    };

    fn frame<'a>(lighting: &'a SceneLighting, skin: &'a [Mat4]) -> FrameConstants<'a> {
        FrameConstants {
            view: Mat4::IDENTITY,
            projection: Mat4::IDENTITY,
            model: Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)),
            eye: Vec3::new(1.0, 2.0, -3.0),
            shadow: &SHADOW,
            lighting,
            light: lighting.stage_light,
            hemisphere: lighting.stage_hemisphere,
            time: 2.0,
            elapsed_time: 0.0,
            object_color: Vec4::ONE,
            fade: FadeColors::default(),
            sub_buffer: CharaSubBufferParams::default(),
            dyn_toon: CharaDynToonLight::OFF,
            glare_target: GlareTarget::Stage,
            screen: (1280, 720),
            skin,
            overrides: &[],
        }
    }

    fn fill_cbuffer(
        cb: &ConstantBuffer,
        size: usize,
        frame: &FrameConstants,
        material: Option<&DrawMaterial>,
    ) -> Vec<u8> {
        let mut bytes = default_bytes(cb, size);
        if let Some(m) = material {
            fill_material_values(cb, &mut bytes, frame, m);
        }
        fill_frame_values(cb, &mut bytes, frame, material);
        bytes
    }

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn matrices_are_stored_as_rows() {
        let lighting = SceneLighting::default();
        let cb = cbuffer(vec![var("g_mWVP_VS", 0, 64)]);
        let f = floats(&fill_cbuffer(&cb, 64, &frame(&lighting, &[]), None));
        // Row 0 of a translation matrix: (1, 0, 0, tx).
        assert_eq!(&f[0..4], &[1.0, 0.0, 0.0, 1.0]);
        assert_eq!(&f[4..8], &[0.0, 1.0, 0.0, 2.0]);
    }

    #[test]
    fn eye_and_light_are_in_object_space() {
        let lighting = SceneLighting::default();
        let cb = cbuffer(vec![
            var("g_vEyePos_VS", 0, 16),
            var("g_vLightVec0_VS", 16, 16),
            var("g_vUserFlag0_VS", 32, 16),
        ]);
        let turned = FrameConstants {
            model: Mat4::from_rotation_translation(
                glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                Vec3::new(1.0, 2.0, 3.0),
            ),
            ..frame(&lighting, &[])
        };
        let f = floats(&fill_cbuffer(&cb, 48, &turned, None));
        let near = |a: &[f32], b: [f32; 3]| (Vec3::from_slice(a) - Vec3::from(b)).length() < 1e-5;
        assert!(near(&f[0..3], [0.0, 0.0, -6.0]));
        // The stage light travels -Y; the model's X axis points up.
        assert!(near(&f[4..7], [1.0, 0.0, 0.0]));
        assert!(near(&f[8..11], [1.0, 2.0, -3.0]));
    }

    #[test]
    fn palette_fills_past_its_reflected_size() {
        let lighting = SceneLighting::default();
        let skin = vec![Mat4::from_translation(Vec3::X * 5.0); 30];
        let cb = cbuffer(vec![var("g_mMatrixPalette_VS", 0, 1152)]);
        let size = (PALETTE_BONES * 48) as usize;
        let f = floats(&fill_cbuffer(&cb, size, &frame(&lighting, &skin), None));
        // Bone 29 (past the game's 24): row 0 ends with its x translation.
        assert_eq!(f[29 * 12 + 3], 5.0);
    }

    #[test]
    fn material_values_come_from_the_emm() {
        let lighting = SceneLighting::default();
        let cb = cbuffer(vec![
            var("g_MaterialScale1_PS", 0, 16),
            var("g_MaterialCol0_PS", 16, 16),
            var("g_bOutputGlareMRT_PS", 32, 4),
        ]);
        assert!(is_material_cbuffer(&cb));
        let f = floats(&fill_cbuffer(
            &cb,
            48,
            &frame(&lighting, &[]),
            Some(&material(&[("MatScale1X", 3.0)])),
        ));
        assert_eq!(&f[0..4], &[3.0, 1.0, 1.0, 1.0]);
        assert_eq!(&f[4..8], &[1.0; 4]);
        assert_eq!(f[8], 0.0);

        // `Glare = 1` enables `g_bOutputGlareMRT_PS` when a glare target is active.
        let bytes = fill_cbuffer(
            &cb,
            48,
            &frame(&lighting, &[]),
            Some(&material(&[("Glare", 1.0)])),
        );
        assert_eq!(u32::from_le_bytes(bytes[32..36].try_into().unwrap()), 1);

        // Disabled when `glare_target` is `None` (e.g. reflection pass).
        let mut no_glare = frame(&lighting, &[]);
        no_glare.glare_target = GlareTarget::None;
        let bytes = fill_cbuffer(&cb, 48, &no_glare, Some(&material(&[("Glare", 1.0)])));
        assert_eq!(u32::from_le_bytes(bytes[32..36].try_into().unwrap()), 0);
    }

    #[test]
    fn light_colours_are_tinted_by_the_material() {
        let mut lighting = SceneLighting::default();
        lighting.stage_light.specular = Vec4::new(1.0, 0.5, 0.25, 2.0);
        let cb = cbuffer(vec![
            var("g_vLightSpc0_PS", 0, 16),
            var("g_vSpecular_PS", 16, 16),
        ]);
        let m = material(&[("MatSpcG", 0.5), ("SpcPower", 15.0)]);
        let f = floats(&fill_cbuffer(&cb, 32, &frame(&lighting, &[]), Some(&m)));
        assert_eq!(&f[..], &[2.0, 0.5, 0.5, 1.0, 1.0, 15.0, 0.0, 0.0]);
    }

    #[test]
    fn buffers_are_shared_unless_the_shader_reads_material_values() {
        let mut unused = var("g_vTexTile01_VS", 16, 16);
        unused.used = false;
        assert!(!is_material_cbuffer(&cbuffer(vec![
            var("g_vFog_VS", 0, 16),
            unused
        ])));
        // An unread, changing variable does not dirty a draw's own buffer.
        let lighting = SceneLighting::default();
        let mut time = var("g_SystemTime_VS", 0, 16);
        time.used = false;
        let cb = cbuffer(vec![time, var("g_vTexTile01_VS", 16, 16)]);
        let f = floats(&fill_cbuffer(
            &cb,
            32,
            &frame(&lighting, &[]),
            Some(&material(&[])),
        ));
        assert_eq!(f, [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn material_state_follows_begin_context() {
        let state = |params: &[(&str, f32)]| MaterialState::from_emm(material(params).emm.as_ref());
        let plain = state(&[]);
        assert_eq!(plain.blend, Blend::Opaque);
        assert!(plain.cull_back && plain.depth_test && plain.depth_write);
        assert!(!state(&[("BackFace", 1.0)]).cull_back);
        assert!(!state(&[("TwoSidedRender", 1.0)]).cull_back);
        let glow = state(&[
            ("AlphaBlend", 1.0),
            ("AlphaBlendType", 1.0),
            ("ZWriteMask", 1.0),
        ]);
        assert_eq!(glow.blend, Blend::Additive);
        assert!(!glow.depth_write);
        let untested = state(&[("ZTestMask", 1.0)]);
        assert!(!untested.depth_test && !untested.depth_write);
        // The blend type alone does not turn blending on.
        assert_eq!(state(&[("AlphaBlendType", 2.0)]).blend, Blend::Opaque);
    }

    #[test]
    fn vertex_inputs_map_to_their_buffer() {
        for (sem, comps, ty) in [
            ("POSITION", 3, 3),
            ("NORMAL", 3, 3),
            ("TEXCOORD", 2, 3),
            ("BLENDINDICES", 4, 2),
            ("BLENDWEIGHT", 3, 3),
        ] {
            assert!(
                VertexSource::Skinned.attribute(sem, 0, comps, ty).is_some(),
                "{sem}"
            );
        }
        assert!(
            VertexSource::Skinned
                .attribute("TANGENT", 0, 3, 3)
                .is_none()
        );
        assert!(VertexSource::Stage.attribute("TANGENT", 0, 3, 3).is_some());
        assert!(
            VertexSource::Stage
                .attribute("BLENDWEIGHT", 0, 3, 3)
                .is_none()
        );
        // The dragon of Dragon Fist has a shader with bones.
        for (sem, comps, ty) in [("BLENDINDICES", 4, 2), ("BLENDWEIGHT", 3, 3)] {
            let (offset, format) = VertexSource::Vfx.attribute(sem, 0, comps, ty).unwrap();
            assert!(
                offset + format.size() <= VertexSource::Vfx.stride(),
                "{sem}"
            );
        }
    }

    #[test]
    fn stage_textures_are_found_by_name() {
        assert_eq!(
            stage_texture_role(Some("Texture_ImageSampler2")),
            Some(StageTextureRole::Slot(2))
        );
        assert_eq!(
            stage_texture_role(Some("State_ImageSampler0")),
            Some(StageTextureRole::Slot(0))
        );
        assert_eq!(
            stage_texture_role(Some("Texture_SamplerCubeMap")),
            Some(StageTextureRole::EnvironmentCube)
        );
        assert_eq!(
            stage_texture_role(Some("Texture_SamplerReflect")),
            Some(StageTextureRole::Reflection)
        );
        assert_eq!(stage_texture_role(None), None);
    }

    #[test]
    fn marks_of_a_beating_show_only_when_asked_for() {
        assert!(has_battle_damage("TOON_UNIF_STAIN3_DFD"));
        assert!(has_battle_damage("AGE_TOON_UNIF_STAIN2_DFD"));
        assert!(has_battle_damage("TOON_UNIF_STN3D2_XVM_DFD_NRP"));
        assert!(!has_battle_damage("TOON_UNIF_STAIN1_DFD"));
        assert!(!has_battle_damage("TOON_UNIF_DFD"));

        let lighting = SceneLighting::default();
        let cb = cbuffer(vec![var("g_MaterialCol3_PS", 0, 16)]);
        let amounts = |battle_damage| {
            let material = DrawMaterial {
                battle_damage,
                ..material(&[("MatCol3R", 0.5), ("MatCol3B", 0.25)])
            };
            floats(&fill_cbuffer(
                &cb,
                16,
                &frame(&lighting, &[]),
                Some(&material),
            ))
        };
        assert_eq!(amounts(Some([false; 2])), [0.0, 0.0, 0.25, 1.0]);
        assert_eq!(amounts(Some([true, false])), [1.0, 0.0, 0.25, 1.0]);
        assert_eq!(amounts(Some([true; 2])), [1.0, 1.0, 0.25, 1.0]);
        // Effects and stages keep what their material says.
        assert_eq!(amounts(None), [0.5, 1.0, 0.25, 1.0]);
    }

    #[test]
    fn character_texture_slots_follow_the_shader_names() {
        let role = |name, register| texture_role(Some(name), register);
        assert_eq!(role("Texture_ImageSampler0", 0), TextureRole::Slot(0));
        assert_eq!(role("Texture_ImageSampler1", 1), TextureRole::Slot(1));
        // The mask of the hair shaders.
        assert_eq!(role("State_ImageSampler2", 2), TextureRole::Slot(2));
        assert_eq!(role("Texture_SamplerToon", 4), TextureRole::Toon);
        assert_eq!(
            role("Texture_ImageSamplerTemp14", 14),
            TextureRole::DynToonLight
        );
        assert_eq!(
            role("Texture_ImageSamplerTemp15", 15),
            TextureRole::EnvironmentToon
        );
        assert_eq!(role("Texture_SamplerReflect", 5), TextureRole::White);
    }

    #[test]
    fn sub_buffer_constants_fill_for_skinned_models_only() {
        let lighting = SceneLighting::default();
        let skin = [Mat4::IDENTITY];
        let cb = cbuffer(vec![
            var("g_mWV_VS_padding", 0, 16),
            var("g_vColor4_PS", 16, 16),
            var("g_vParam8_PS", 32, 16),
            var("g_vParam9_PS", 48, 16),
            var("g_vParam10_PS", 64, 16),
        ]);
        let sub_buffer = CharaSubBufferParams {
            toon_flags: crate::sub_buffer::toon_flags::TYPE_SCANLINE,
            tint: Vec4::new(1.0, 0.8, 0.6, 0.75),
            fresnel: Vec4::new(0.5, 2.0, 3.0, 1.0),
            slice: Vec4::new(0.0, 10.0, 1.0, 4.0),
            skew_stripe: Vec4::new(1.0, 1.0, 1.0, 1.0),
            merges_last: false,
        };
        let skinned = FrameConstants {
            sub_buffer,
            ..frame(&lighting, &skin)
        };
        let f = floats(&fill_cbuffer(&cb, 80, &skinned, None));
        assert_eq!(&f[0..4], &[0x73 as f32, 0.0, 0.0, 0.0]);
        assert_eq!(&f[4..8], &[1.0, 0.8, 0.6, 0.75]);
        assert_eq!(&f[8..12], &[0.5, 2.0, 3.0, 1.0]);
        assert_eq!(&f[12..16], &[0.0, 10.0, 1.0, 4.0]);
        assert_eq!(&f[16..20], &[1.0, 1.0, 1.0, 1.0]);

        // Unskinned (stage/VFX) draws leave those slots at default zero.
        let unskinned = FrameConstants {
            sub_buffer,
            ..frame(&lighting, &[])
        };
        let g = floats(&fill_cbuffer(&cb, 80, &unskinned, None));
        assert!(g.iter().all(|&x| x == 0.0));
    }
}
