//! Techniques that are built into the game's `xgcore.dll` instead of its
//! `data.cpk`, written anew.
//!
//! The engine only asks for the user's `data.cpk`, and a browser could not find
//! the DLL beside it. `DecalColor` is the only one that a material names, and it
//! is two lines of maths. What it computes was read from the shaders
//! `DecalColor_VS` (file offset 0x32aa90 of the DLL of 1.27.00) and
//! `DecalColor_PS` (0x245950).

use toki_formats::dxbc::wgsl::{
    ResourceBinding, ResourceKind, TextureDim, TextureSample, Translated, VertexInput,
};
use toki_formats::dxbc::{
    Binding, BindingKind, CbVariable, ConstantBuffer, Shader, SigElement, Stage,
};

use crate::game_shader::LoadedTechnique;

/// The technique of this name, in any case.
pub(crate) fn technique(name: &str) -> Option<LoadedTechnique> {
    name.eq_ignore_ascii_case("DecalColor").then(decal_color)
}

const FLOAT: u32 = 3;
const MATRIX_SIZE: u32 = 64;

fn decal_color() -> LoadedTechnique {
    let matrices = "vs_matrix_cb";
    let resource = |binding, stage, name: &str, kind| ResourceBinding {
        binding,
        stage,
        register: 0,
        name: Some(name.to_owned()),
        kind,
    };
    let input = |location, semantic: &str, components| VertexInput {
        location,
        semantic: semantic.to_owned(),
        semantic_index: 0,
        component_type: FLOAT,
        components,
    };
    let target = |index| SigElement {
        semantic: "SV_TARGET".to_owned(),
        semantic_index: index,
        system_value: 0,
        component_type: FLOAT,
        register: index,
        mask: 0xf,
        rw_mask: 0,
    };
    LoadedTechnique {
        name: "DecalColor".to_owned(),
        vs: Shader {
            bindings: vec![Binding {
                name: matrices.to_owned(),
                kind: BindingKind::ConstantBuffer,
                slot: 0,
                count: 1,
            }],
            cbuffers: vec![ConstantBuffer {
                name: matrices.to_owned(),
                size: MATRIX_SIZE,
                variables: vec![CbVariable {
                    name: "g_mWVP_VS".to_owned(),
                    offset: 0,
                    size: MATRIX_SIZE,
                    used: true,
                    default: None,
                }],
            }],
            ..shader(Stage::Vertex)
        },
        ps: Shader {
            outputs: vec![target(0), target(1)],
            ..shader(Stage::Pixel)
        },
        translated: Translated {
            source: include_str!("shaders/decal_color.wgsl").to_owned(),
            vertex_entry: "vs_main",
            fragment_entry: "ps_main",
            bindings: vec![
                resource(
                    0,
                    Stage::Vertex,
                    matrices,
                    ResourceKind::Uniform { size: MATRIX_SIZE },
                ),
                resource(
                    1,
                    Stage::Pixel,
                    "Texture_ImageSampler0",
                    ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: TextureSample::Float,
                    },
                ),
                resource(
                    2,
                    Stage::Pixel,
                    "State_ImageSampler0",
                    ResourceKind::Sampler { comparison: false },
                ),
            ],
            vertex_inputs: vec![
                input(0, "POSITION", 3),
                input(1, "TEXCOORD", 2),
                input(2, "COLOR", 4),
            ],
        },
    }
}

fn shader(stage: Stage) -> Shader {
    Shader {
        stage,
        major: 5,
        minor: 0,
        inputs: Vec::new(),
        outputs: Vec::new(),
        bindings: Vec::new(),
        cbuffers: Vec::new(),
        instructions: Vec::new(),
    }
}
