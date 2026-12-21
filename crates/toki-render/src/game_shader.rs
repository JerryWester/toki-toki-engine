//! Characters drawn with the game's own shaders.
//!
//! The game's compiled Direct3D 11 shaders are read from the user's
//! `data.cpk` at load time (`adam_shader/*.emz`), translated to WGSL by
//! [`toki_formats::dxbc::wgsl`], and run with the constants the engine fills
//! the way the game's CPU side does (`dbxv2_slop_decomp`). Nothing from the
//! game ships with the engine.
//!
//! Constant buffers are filled by the variable names in each shader's
//! reflection data:
//!
//! - Matrices and the bone palette: `Eva::EmModel` / `ModelRenderer` upload
//!   three rows per bone at VS `c99` (`g_mMatrixPalette_VS`) and transposed
//!   world/view/projection matrices. The palette is resized here to hold
//!   every bone of the skeleton, so vertices keep skeleton-wide indices.
//! - Material colours and scales (`g_MaterialCol*`, `g_MaterialScale*`):
//!   the `.emm` `MatCol*` / `MatScale*` parameters over the driver defaults
//!   (`EmShaderDriverParam.cpp`: colour 1, scale 1, offset 0).
//! - DynToon light (`g_vColor0-2_PS` = PS `c94-96`, `g_vParam3-5_PS` =
//!   `c113-115`): `DynToonLightInterface::ApplyShaderConstants`, with the
//!   `DynToonLightSourceBasic` defaults (base alpha 1, no attenuation, rim 0).
//! - Colour customisation (`g_vColor7-11_PS` = `c101-105`): the
//!   "no customisation" values of `DynToonRenderingUnitEmtc::SetShaderParameter`.
//! - Fade (`g_vFadeMulti/Rim/Add_PS`): `EmShaderContext` defaults.
//!
//! Anything else keeps the default stored in the shader, or zero.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Vec3, Vec4};
use toki_formats::dxbc::wgsl::{self, ResourceKind, TextureDim, TextureSample, Translated};
use toki_formats::dxbc::{ConstantBuffer, Shader, Stage};
use toki_formats::emb::EmmMaterial;
use toki_formats::shader_archive::ShaderArchive;

use crate::lighting::SceneLighting;

/// Bones a palette holds: every bone of the skeleton (see `chara::MAX_BONES`).
pub const PALETTE_BONES: u32 = crate::chara::MAX_BONES as u32;

/// The cbuffer holding the bone palette, resized to [`PALETTE_BONES`].
const PALETTE_CBUFFER: &str = "vs_mtxplt_cb";

/// What one vertex input of a translated shader reads from `GpuSkinnedVertex`.
fn vertex_attribute(semantic: &str, index: u32, components: u32, component_type: u32) -> Option<(u64, wgpu::VertexFormat)> {
    use wgpu::VertexFormat as F;
    let float = |n| match n {
        1 => Some(F::Float32),
        2 => Some(F::Float32x2),
        3 => Some(F::Float32x3),
        _ => Some(F::Float32x4),
    };
    match (semantic, index) {
        ("POSITION", 0) if component_type == 3 && components <= 3 => Some((0, float(components)?)),
        ("NORMAL", 0) if component_type == 3 && components <= 3 => Some((12, float(components)?)),
        ("TEXCOORD", 0) if component_type == 3 && components <= 2 => Some((24, float(components)?)),
        ("BLENDINDICES", 0) => Some((
            32,
            match (component_type, components) {
                (2, 4) => F::Sint32x4,
                (1, 4) => F::Uint32x4,
                _ => return None,
            },
        )),
        ("BLENDWEIGHT", 0) if component_type == 3 => Some((48, float(components)?)),
        _ => None,
    }
}

/// A translated technique with its pipelines.
pub struct GameTechnique {
    pub name: String,
    vs: Shader,
    ps: Shader,
    translated: Translated,
    layout: wgpu::BindGroupLayout,
    opaque: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
}

impl GameTechnique {
    pub fn pipeline(&self, alpha_blend: bool) -> &wgpu::RenderPipeline {
        if alpha_blend { &self.blended } else { &self.opaque }
    }

    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    pub fn bindings(&self) -> &[wgsl::ResourceBinding] {
        &self.translated.bindings
    }

    /// The reflected constant buffer behind a uniform binding.
    pub fn cbuffer(&self, b: &wgsl::ResourceBinding) -> Option<&ConstantBuffer> {
        let shader = if b.stage == Stage::Vertex { &self.vs } else { &self.ps };
        shader.cbuffer_at_slot(b.register)
    }
}

/// The game's shader library plus every technique translated so far.
pub struct GameShaderCache {
    archive: ShaderArchive,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    techniques: HashMap<String, Option<Arc<GameTechnique>>>,
}

impl GameShaderCache {
    pub fn new(archive: ShaderArchive, color_format: wgpu::TextureFormat, depth_format: wgpu::TextureFormat) -> Self {
        Self {
            archive,
            color_format,
            depth_format,
            techniques: HashMap::new(),
        }
    }

    /// The technique a material names, translated and compiled on first use.
    /// `None` when the game has no such technique or it cannot run here; the
    /// caller then draws with the engine's own shader.
    pub fn technique(&mut self, device: &wgpu::Device, name: &str) -> Option<Arc<GameTechnique>> {
        let key = name.to_ascii_uppercase();
        if let Some(t) = self.techniques.get(&key) {
            return t.clone();
        }
        let built = match self.build(device, name) {
            Ok(t) => {
                log::info!("Game shader {name}: translated");
                Some(Arc::new(t))
            }
            Err(e) => {
                log::warn!("Game shader {name}: using the engine shader ({e})");
                None
            }
        };
        self.techniques.insert(key, built.clone());
        built
    }

    fn build(&self, device: &wgpu::Device, name: &str) -> Result<GameTechnique, String> {
        let t = self.archive.technique(name).ok_or("no such technique")?;
        let (vs, ps) = self.archive.technique_shaders(t).map_err(|e| e.to_string())?;
        let opts = wgsl::Options {
            color_targets: 1,
            min_cbuffer_rows: vec![(PALETTE_CBUFFER.to_owned(), PALETTE_BONES * 3)],
            linearize_target0: self.color_format.remove_srgb_suffix() != self.color_format,
        };
        let translated = wgsl::translate_pair(&vs, &ps, &opts).map_err(|e| e.to_string())?;
        validate(&translated.source)?;

        // Vertex layout: every input must come from the engine's vertex.
        let mut attributes = Vec::new();
        for input in &translated.vertex_inputs {
            let (offset, format) =
                vertex_attribute(&input.semantic, input.semantic_index, input.components, input.component_type)
                    .ok_or_else(|| format!("vertex input {}{} not available", input.semantic, input.semantic_index))?;
            attributes.push(wgpu::VertexAttribute {
                format,
                offset,
                shader_location: input.location,
            });
        }

        let entries: Vec<wgpu::BindGroupLayoutEntry> = translated
            .bindings
            .iter()
            .map(|b| wgpu::BindGroupLayoutEntry {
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
            })
            .collect();
        for b in &translated.bindings {
            if let ResourceKind::Texture { dim, sample } = &b.kind
                && (*dim != TextureDim::D2 || *sample != TextureSample::Float)
            {
                return Err(format!("texture t{} is not a plain 2D texture", b.register));
            }
            if let ResourceKind::Sampler { comparison: true } = b.kind {
                return Err(format!("sampler s{} is a comparison sampler", b.register));
            }
        }

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game-shader-bgl"),
            entries: &entries,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(translated.source.as_str().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game-shader-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |blend: wgpu::BlendState, depth_write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(translated.vertex_entry),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: crate::chara::SKINNED_VERTEX_SIZE as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attributes,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(translated.fragment_entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.color_format,
                        blend: Some(blend),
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
                    format: self.depth_format,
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
        let opaque = make(wgpu::BlendState::REPLACE, true);
        let blended = make(wgpu::BlendState::ALPHA_BLENDING, false);
        Ok(GameTechnique {
            name: t.name.clone(),
            vs,
            ps,
            translated,
            layout,
            opaque,
            blended,
        })
    }
}

/// Checks translated WGSL with the same front end wgpu uses, so a bad
/// translation falls back instead of failing pipeline creation.
fn validate(source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.message().to_owned())?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::default())
        .validate(&module)
        .map_err(|e| e.as_inner().to_string())?;
    Ok(())
}

/// Per-frame inputs shared by every game-shader draw of one character.
pub struct FrameConstants<'a> {
    pub view: Mat4,
    pub projection: Mat4,
    pub model: Mat4,
    pub eye: Vec3,
    pub lighting: &'a SceneLighting,
    /// Where the DynToon light sits (`g_vParam5_PS`).
    pub light_position: Vec3,
    pub screen: (u32, u32),
    pub skin: &'a [Mat4],
    /// Values that replace what [`variable_value`] would give, by variable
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

fn emm_vec4(emm: Option<&EmmMaterial>, prefix: &str, index: &str, suffixes: [&str; 4], default: [f32; 4]) -> [f32; 4] {
    let mut out = default;
    for (i, s) in suffixes.iter().enumerate() {
        if let Some(v) = emm_param(emm, &format!("{prefix}{index}{s}")) {
            out[i] = v;
        }
    }
    out
}

/// The value the game would put in a constant-buffer variable, as floats,
/// or `None` to keep the shader's default.
fn variable_value(name: &str, frame: &FrameConstants, emm: Option<&EmmMaterial>) -> Option<Vec<f32>> {
    let lit = frame.lighting;
    let v4 = |v: Vec4| Some(v.to_array().to_vec());
    // Strip the stage suffix: the same drivers feed `_VS` and `_PS` copies.
    let base = name.strip_suffix("_VS").or_else(|| name.strip_suffix("_PS")).unwrap_or(name);
    match base {
        "g_mWVP" => Some(rows(frame.projection * frame.view * frame.model, 4)),
        "g_mWV" => Some(rows(frame.view * frame.model, 4)),
        "g_mW" => Some(rows(frame.model, 4)),
        "g_mVP" => Some(rows(frame.projection * frame.view, 4)),
        "g_mV" => Some(rows(frame.view, 4)),
        "g_mP" => Some(rows(frame.projection, 4)),
        "g_mMatrixPalette" => Some(frame.skin.iter().flat_map(|m| rows(*m, 3)).collect()),
        "g_vLightVec0" => v4(lit.light_vector().extend(0.0)),
        "g_vEyePos" => v4(frame.eye.extend(1.0)),
        "g_vScreen" => {
            let (w, h) = (frame.screen.0.max(1) as f32, frame.screen.1.max(1) as f32);
            Some(vec![w, h, 1.0 / w, 1.0 / h])
        }
        "g_vFadeMulti" => Some(vec![1.0, 1.0, 1.0, 0.0]),
        // DynToon light (DynToonLightSourceBasic defaults, diffuse/specular from the scene).
        "g_vColor0" => v4(SceneLighting::light_color(lit.diffuse)),
        "g_vColor1" => Some(vec![0.0, 0.0, 0.0, 1.0]),
        "g_vColor2" => v4(SceneLighting::light_color(lit.specular)),
        "g_vParam3" => Some(vec![1.0, 0.0, 0.0, 0.0]),
        "g_vParam4" => Some(vec![0.0; 4]),
        "g_vParam5" => v4(frame.light_position.extend(1.0)),
        // Colour customisation off.
        "g_vColor7" => Some(vec![0.0; 4]),
        "g_vColor8" | "g_vColor9" | "g_vColor10" | "g_vColor11" => Some(vec![0.0, 0.0, 0.0, 1.0]),
        // Avoid dividing by zero where the shader quantises toon coordinates.
        "g_vParam11" => Some(vec![0.0, 0.0, 0.0, 1.0]),
        _ => {
            for (prefix, emm_prefix, suffixes, default) in [
                ("g_MaterialCol", "MatCol", ["R", "G", "B", "A"], [1.0; 4]),
                ("g_MaterialScale", "MatScale", ["X", "Y", "Z", "W"], [1.0; 4]),
                ("g_MaterialOffset", "MatOffset", ["X", "Y", "Z", "W"], [0.0; 4]),
            ] {
                if let Some(index) = base.strip_prefix(prefix) {
                    return Some(emm_vec4(emm, emm_prefix, index, suffixes, default).to_vec());
                }
            }
            None
        }
    }
}

/// Booleans the game sets in `cb_*_bool` buffers.
fn bool_value(name: &str) -> Option<bool> {
    match name {
        "g_bSkinning_VS" => Some(true),
        "g_bOutputGlareMRT_PS" => Some(false),
        _ => None,
    }
}

/// Fills one constant buffer's bytes.
pub fn fill_cbuffer(cb: &ConstantBuffer, size: usize, frame: &FrameConstants, emm: Option<&EmmMaterial>) -> Vec<u8> {
    let mut bytes = vec![0u8; size];
    for v in &cb.variables {
        let start = v.offset as usize;
        if start >= size {
            continue;
        }
        if let Some(d) = &v.default {
            let n = d.len().min(size - start);
            bytes[start..start + n].copy_from_slice(&d[..n]);
        }
        if let Some(b) = bool_value(&v.name) {
            bytes[start..start + 4].copy_from_slice(&u32::from(b).to_le_bytes());
            continue;
        }
        let overridden = frame.overrides.iter().find(|(n, _)| *n == v.name).map(|(_, x)| x.clone());
        if let Some(values) = overridden.or_else(|| variable_value(&v.name, frame, emm)) {
            // The palette may run past its reflected size (it was resized).
            let limit = if v.name.starts_with("g_mMatrixPalette") { size - start } else { (v.size as usize).min(size - start) };
            let n = (values.len() * 4).min(limit);
            let raw: Vec<u8> = values.iter().flat_map(|f| f.to_le_bytes()).collect();
            bytes[start..start + n].copy_from_slice(&raw[..n]);
        }
    }
    bytes
}

/// Whether a constant buffer depends on the material (so each draw needs its own).
pub fn is_material_cbuffer(cb: &ConstantBuffer) -> bool {
    cb.variables.iter().any(|v| v.name.starts_with("g_Material"))
}

/// Which character texture a translated shader's texture slot reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureRole {
    /// `DATA000`: the paint / line mask map (`Texture_ImageSampler1`).
    Data,
    /// The `.dyt.emb` toon ramp (`Texture_SamplerToon`, and the temp slot 14
    /// that the toon shaders sample with the same layout).
    Toon,
    /// `ImageSamplerTemp15`: a two-row lookup the toon shaders index with the
    /// view-space normal and *add* to the toon colour (a scene light/glow
    /// texture the scene fills; not recovered yet). Black adds nothing.
    Black,
    /// Anything else: a neutral white texture.
    White,
}

pub fn texture_role(name: Option<&str>, register: u32) -> TextureRole {
    let name = name.unwrap_or("");
    if name.contains("SamplerToon") || register == 4 || register == 14 {
        TextureRole::Toon
    } else if name.ends_with("Temp15") || register == 15 {
        TextureRole::Black
    } else if name.ends_with("ImageSampler1") || register == 1 {
        TextureRole::Data
    } else {
        TextureRole::White
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::dxbc::CbVariable;

    fn var(name: &str, offset: u32, size: u32) -> CbVariable {
        CbVariable {
            name: name.into(),
            offset,
            size,
            used: true,
            default: None,
        }
    }

    fn frame<'a>(lighting: &'a SceneLighting, skin: &'a [Mat4]) -> FrameConstants<'a> {
        FrameConstants {
            view: Mat4::IDENTITY,
            projection: Mat4::IDENTITY,
            model: Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)),
            eye: Vec3::ZERO,
            lighting,
            light_position: Vec3::Y,
            screen: (1280, 720),
            skin,
            overrides: &[],
        }
    }

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
    }

    #[test]
    fn matrices_are_stored_as_rows() {
        let lighting = SceneLighting::default();
        let cb = ConstantBuffer {
            name: "vs_matrix_cb".into(),
            size: 64,
            variables: vec![var("g_mWVP_VS", 0, 64)],
        };
        let f = floats(&fill_cbuffer(&cb, 64, &frame(&lighting, &[]), None));
        // Row 0 of a translation matrix: (1, 0, 0, tx).
        assert_eq!(&f[0..4], &[1.0, 0.0, 0.0, 1.0]);
        assert_eq!(&f[4..8], &[0.0, 1.0, 0.0, 2.0]);
    }

    #[test]
    fn palette_fills_past_its_reflected_size() {
        let lighting = SceneLighting::default();
        let skin = vec![Mat4::from_translation(Vec3::X * 5.0); 30];
        let cb = ConstantBuffer {
            name: PALETTE_CBUFFER.into(),
            size: 1152,
            variables: vec![var("g_mMatrixPalette_VS", 0, 1152)],
        };
        let size = (PALETTE_BONES * 48) as usize;
        let f = floats(&fill_cbuffer(&cb, size, &frame(&lighting, &skin), None));
        // Bone 29 (past the game's 24): row 0 ends with its x translation.
        assert_eq!(f[29 * 12 + 3], 5.0);
    }

    #[test]
    fn material_values_come_from_the_emm() {
        let lighting = SceneLighting::default();
        let emm = EmmMaterial {
            name: "m".into(),
            shader: "TOON_UNIF_STAIN3_DFD".into(),
            params: vec![toki_formats::emb::EmmParam {
                name: "MatScale1X".into(),
                ty: 0,
                raw: 3.0f32.to_bits(),
            }],
        };
        let cb = ConstantBuffer {
            name: "ps_common_cb".into(),
            size: 48,
            variables: vec![var("g_MaterialScale1_PS", 0, 16), var("g_MaterialCol0_PS", 16, 16), var("g_bOutputGlareMRT_PS", 32, 4)],
        };
        assert!(is_material_cbuffer(&cb));
        let f = floats(&fill_cbuffer(&cb, 48, &frame(&lighting, &[]), Some(&emm)));
        assert_eq!(&f[0..4], &[3.0, 1.0, 1.0, 1.0]);
        assert_eq!(&f[4..8], &[1.0; 4]);
        assert_eq!(f[8], 0.0);
    }

    #[test]
    fn toon_shader_inputs_are_available() {
        for (sem, comps, ty) in [("POSITION", 3, 3), ("NORMAL", 3, 3), ("TEXCOORD", 2, 3), ("BLENDINDICES", 4, 2), ("BLENDWEIGHT", 3, 3)] {
            assert!(vertex_attribute(sem, 0, comps, ty).is_some(), "{sem}");
        }
        assert!(vertex_attribute("TANGENT", 0, 3, 3).is_none());
    }
}
