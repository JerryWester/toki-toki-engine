//! The shaders of the characters that can be picked, to have them ready before
//! one is.
//!
//! The materials of a character say which it takes, but reading them all would
//! hold up the launch longer than the shaders do. So this lists what the
//! costumes in `chara_select_table.cst` of 1.27.00 name. A character with
//! another shader, such as one of a mod, still shows up, after a short stop.

use crate::game_shader::{Blend, MaterialState, VertexSource};

const OPAQUE: &[&str] = &[
    "AGE_TOON_UNIF_HAIR_DFD",
    "AGE_TOON_UNIF_STAIN2_DFD",
    "TOON_DFD",
    "TOON_UNIF_DFD",
    "TOON_UNIF_ENV",
    "TOON_UNIF_ENV_ADD",
    "TOON_UNIF_ENV_OWR",
    "TOON_UNIF_EYE_MUT0_DFD",
    "TOON_UNIF_EYE_MUT1_DFD",
    "TOON_UNIF_EYE_MUT2_DFD",
    "TOON_UNIF_EYE_MUT3_DFD",
    "TOON_UNIF_HAIR_DFD",
    "TOON_UNIF_HAIR_DFD_STN",
    "TOON_UNIF_SCROLL",
    "TOON_UNIF_STAIN1D2_XVM_DFD",
    "TOON_UNIF_STAIN1_DFD",
    "TOON_UNIF_STAIN1_DFDAA",
    "TOON_UNIF_STAIN1_DFD_OWR",
    "TOON_UNIF_STAIN1_MSK_DFD",
    "TOON_UNIF_STAIN2D2_XVM_DFD",
    "TOON_UNIF_STAIN2_DFD",
    "TOON_UNIF_STAIN2_DFDAA",
    "TOON_UNIF_STAIN2_DFDATH",
    "TOON_UNIF_STAIN2_DFD_OWR",
    "TOON_UNIF_STAIN2_MSK_DFD",
    "TOON_UNIF_STAIN3D2_XVM_DFD",
    "TOON_UNIF_STAIN3_DFD",
    "TOON_UNIF_STAIN3_DFDAA",
    "TOON_UNIF_STAIN3_DFDATH",
    "TOON_UNIF_STAIN3_DFD_OWR",
    "TOON_UNIF_STAIN3_MSK_DFD",
    "TOON_UNIF_STN3D2_XVM_DFD_NRP",
];

const BLENDED: &[(&str, Blend)] = &[
    ("TOON_UNIF_DFD", Blend::Additive),
    ("TOON_UNIF_ENV_OWR", Blend::Alpha),
    ("TOON_UNIF_STAIN1_DFD", Blend::Alpha),
    ("TOON_UNIF_STAIN2_DFD", Blend::Alpha),
];

const TWO_SIDED: &[&str] = &["TOON_UNIF_HAIR_DFD_STN"];

/// What [`warm_up`](crate::game_shader::GameShaderCache::warm_up) takes.
pub(crate) fn draws() -> impl Iterator<Item = (&'static str, VertexSource, MaterialState)> {
    let opaque = OPAQUE.iter().map(|name| (*name, Blend::Opaque, true));
    let blended = BLENDED.iter().map(|(name, blend)| (*name, *blend, true));
    let two_sided = TWO_SIDED.iter().map(|name| (*name, Blend::Opaque, false));
    (opaque.chain(blended).chain(two_sided)).map(|(name, blend, cull_back)| {
        let state = MaterialState {
            blend,
            cull_back,
            fighter: true,
            ..MaterialState::from_emm(None)
        };
        (name, VertexSource::Skinned, state)
    })
}
