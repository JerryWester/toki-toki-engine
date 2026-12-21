//! Assembles a skinned character costume + idle animation directly from a CPK archive.
//!
//! Uses the same two-phase pattern as [`crate::stage`]:
//! 1. [`CharaDef::resolve`] inspects the CPK TOC and lists the archive paths for
//!    the character skeleton (`.esk`), animations (`.ean`), and costume parts
//!    (`.emd`, `.emm`, `.emb`, `.dyt.emb`, optional `*_scd.esk`).
//! 2. The caller reads those entries in memory (native `CpkReader` or browser
//!    `File.slice()`) and passes them to [`build_character`].

use std::collections::HashMap;

use glam::Mat4;

use crate::cpk::CpkToc;
use crate::dds::{self, RgbaImage};
use crate::ean::{Ean, EanClip};
use crate::emb::{Emb, Emm};
use crate::emd::Emd;
use crate::esk::Esk;
use crate::{FormatError, Result};

const CHARA_ROOT: &str = "data/chara";

/// One body/clothing/hair part of a character costume.
#[derive(Debug, Clone)]
pub struct CharaPartDef {
    pub name: String,
    pub emd: String,
    pub emm: Option<String>,
    pub emb: Option<String>,
    pub dyt_emb: Option<String>,
    pub scd_esk: Option<String>,
}

/// Resolved list of archive files needed to load a character costume.
#[derive(Debug, Clone)]
pub struct CharaDef {
    pub code: String,
    pub costume: u32,
    pub esk: String,
    pub ean: Option<String>,
    /// `{code}_PLAYER.bcm`: the character's battle command tree.
    pub bcm: Option<String>,
    /// `{code}_PLAYER.bac`: the character's actions.
    pub bac: Option<String>,
    /// `CMN/CMN.bac`: actions shared by every character.
    pub cmn_bac: Option<String>,
    /// `CMN/CMN.ean`: the animations `CMN.bac` plays (EAN type 0).
    pub cmn_ean: Option<String>,
    pub parts: Vec<CharaPartDef>,
}

impl CharaDef {
    /// Discovers a character costume's skeleton, animation bank, and non-LOD parts from the TOC.
    pub fn resolve(toc: &CpkToc, code: &str, costume: u32) -> Option<Self> {
        let dir = format!("{CHARA_ROOT}/{code}/");
        let exists = |p: &str| toc.find(p).is_some();

        let esk = format!("{dir}{code}_{costume:03}.esk");
        if !exists(&esk) {
            return None;
        }
        let ean = format!("{dir}{code}.ean");
        let bcm = format!("{dir}{code}_PLAYER.bcm");
        let bac = format!("{dir}{code}_PLAYER.bac");
        let cmn_bac = format!("{CHARA_ROOT}/CMN/CMN.bac");
        let cmn_ean = format!("{CHARA_ROOT}/CMN/CMN.ean");

        let part_prefix = format!("{dir}{code}_{costume:03}_");
        let mut part_stems: Vec<String> = toc
            .with_prefix(&part_prefix)
            .filter_map(|e| {
                let tail = e.path.strip_prefix(&dir)?;
                let stem = tail.strip_suffix(".emd")?;
                if stem.contains('/') || stem.contains("_LOD") {
                    return None;
                }
                Some(stem.to_owned())
            })
            .collect();
        part_stems.sort();
        part_stems.dedup();

        let mut parts = Vec::with_capacity(part_stems.len());
        for stem in part_stems {
            let emd = format!("{dir}{stem}.emd");
            let emm = format!("{dir}{stem}.emm");
            let emb = format!("{dir}{stem}.emb");
            let dyt = format!("{dir}{stem}.dyt.emb");
            let scd_esk = format!("{dir}{stem}.esk");

            parts.push(CharaPartDef {
                name: stem,
                emd,
                emm: exists(&emm).then_some(emm),
                emb: exists(&emb).then_some(emb),
                dyt_emb: exists(&dyt).then_some(dyt),
                scd_esk: exists(&scd_esk).then_some(scd_esk),
            });
        }

        (!parts.is_empty()).then(|| Self {
            code: code.to_owned(),
            costume,
            esk,
            ean: exists(&ean).then_some(ean),
            bcm: exists(&bcm).then_some(bcm),
            bac: exists(&bac).then_some(bac),
            cmn_bac: exists(&cmn_bac).then_some(cmn_bac),
            cmn_ean: exists(&cmn_ean).then_some(cmn_ean),
            parts,
        })
    }

    /// Unique archive paths to read from the CPK.
    pub fn required_paths(&self) -> Vec<String> {
        let mut out = vec![self.esk.clone()];
        if let Some(ean) = &self.ean {
            out.push(ean.clone());
        }
        for p in [&self.bcm, &self.bac, &self.cmn_bac, &self.cmn_ean]
            .into_iter()
            .flatten()
        {
            out.push(p.clone());
        }
        for p in &self.parts {
            for path in [
                Some(&p.emd),
                p.emm.as_ref(),
                p.emb.as_ref(),
                p.dyt_emb.as_ref(),
                p.scd_esk.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                if !out.contains(path) {
                    out.push(path.clone());
                }
            }
        }
        out
    }
}

/// Skinned vertex ready for GPU upload (bone indices reference the unified [`CharaAsset::skeleton`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinnedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub bone_indices: [u32; 4],
    pub bone_weights: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaMaterial {
    /// Index into [`CharaAsset::textures`] for the `DATA000` paint/line/eye map.
    pub data_tex: Option<usize>,
    /// Index into [`CharaAsset::textures`] for the 128×128 `.dyt.emb[0]` toon ramp.
    pub dyt_tex: Option<usize>,
    /// Palette band (`MatScale1X`, 0..7) selecting the 16px band inside the DYT ramp.
    pub dyt_band: f32,
    /// True for eye shaders (`TOON_UNIF_EYE_*`), which use `DATA000` directly as sclera/iris color.
    pub is_eye: bool,
    pub alpha_blend: bool,
    /// Lighting parameters the `.emm` sets, defaulted like the game's shader drivers.
    pub lighting: CharaLightingParams,
}

/// Per-material lighting parameters, named and defaulted as the game's
/// `Eva::EmShaderDriverParam*` drivers initialize them
/// (`dbxv2_slop_decomp` `src/xgcore/Eva/EmShaderDriverParam.cpp`).
///
/// An `.emm` parameter only overrides the default when the material lists it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaLightingParams {
    /// `MatDifR/G/B`: multiplies the key light's diffuse colour (default 1).
    pub mat_dif: [f32; 3],
    /// `MatSpcR/G/B`: multiplies the key light's specular colour (default 1).
    pub mat_spc: [f32; 3],
    /// `SpcCoeff` (default 1).
    pub spc_coeff: f32,
    /// `SpcPower` (default 8).
    pub spc_power: f32,
    /// `RimCoeff` (default 0: no material rim unless the `.emm` asks for one).
    pub rim_coeff: f32,
    /// `RimPower` (default 8).
    pub rim_power: f32,
}

impl Default for CharaLightingParams {
    fn default() -> Self {
        Self {
            mat_dif: [1.0; 3],
            mat_spc: [1.0; 3],
            spc_coeff: 1.0,
            spc_power: 8.0,
            rim_coeff: 0.0,
            rim_power: 8.0,
        }
    }
}

impl CharaLightingParams {
    /// Reads the parameters a material sets over the driver defaults.
    pub fn from_material(mat: Option<&crate::emb::EmmMaterial>) -> Self {
        let mut out = Self::default();
        let Some(mat) = mat else {
            return out;
        };
        let read = |name: &str, dst: &mut f32| {
            if let Some(p) = mat.param(name) {
                *dst = p.as_f32();
            }
        };
        for (i, c) in ["R", "G", "B"].iter().enumerate() {
            read(&format!("MatDif{c}"), &mut out.mat_dif[i]);
            read(&format!("MatSpc{c}"), &mut out.mat_spc[i]);
        }
        read("SpcCoeff", &mut out.spc_coeff);
        read("SpcPower", &mut out.spc_power);
        read("RimCoeff", &mut out.rim_coeff);
        read("RimPower", &mut out.rim_power);
        out
    }
}

#[derive(Debug, Clone)]
pub struct CharaDraw {
    pub name: String,
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
    pub material: CharaMaterial,
    /// The `.emm` material as stored: its shader (technique) name and every
    /// parameter, for renderers that run the game's own shaders.
    pub emm: Option<crate::emb::EmmMaterial>,
}

#[derive(Debug, Clone)]
pub struct CharaTexture {
    pub image: RgbaImage,
    pub srgb: bool,
}

/// A fully assembled skinned character ready for GPU upload and pose evaluation.
#[derive(Debug, Clone)]
pub struct CharaAsset {
    pub code: String,
    pub costume: u32,
    pub skeleton: Esk,
    pub inv_bind: Vec<Mat4>,
    /// Full character `#EAN` animation bank (all clips indexed by BAC `ean_index`).
    pub ean: Option<Ean>,
    /// Parsed `{code}_PLAYER.bcm` command tree.
    pub bcm: Option<crate::bcm::BcmFile>,
    /// Parsed `{code}_PLAYER.bac`.
    pub bac: Option<crate::bac::BacFile>,
    /// Parsed `CMN.bac`.
    pub cmn_bac: Option<crate::bac::BacFile>,
    /// Parsed `CMN.ean`.
    pub cmn_ean: Option<Ean>,
    pub draws: Vec<CharaDraw>,
    pub textures: Vec<CharaTexture>,
    pub warnings: Vec<String>,
}

impl CharaAsset {
    pub fn triangle_count(&self) -> usize {
        self.draws.iter().map(|d| d.indices.len() / 3).sum()
    }

    /// Convenience accessor for clip `[0]` (`*_BAS_STAND` idle).
    pub fn idle_clip(&self) -> Option<&EanClip> {
        self.ean.as_ref().and_then(|e| e.clip(0))
    }
}

/// Assembles a [`CharaAsset`] from the archive entries listed by [`CharaDef::required_paths`].
pub fn build_character<'a>(
    def: &CharaDef,
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
) -> Result<CharaAsset> {
    let mut warnings = Vec::new();
    let esk_bytes = files(&def.esk).ok_or(FormatError::Unsupported("missing character .esk"))?;
    let mut skeleton = Esk::parse(esk_bytes)?;
    let main_bind_world = skeleton.bind_world_matrices();
    let main_bone_by_name: HashMap<String, usize> = skeleton
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.clone(), i))
        .collect();

    // Merge companion SCD physics skeletons (hair, obi, armor skirts) into the unified
    // skeleton, and record each SCD part's bind-space offset from its local attachment
    // root (e.g. `b_C_Head` at origin in `hair_scd.esk`) into character bind space.
    let mut part_offsets: HashMap<String, Mat4> = HashMap::new();
    for part in &def.parts {
        if let Some(scd_path) = &part.scd_esk {
            if let Some(bytes) = files(scd_path) {
                match Esk::parse(bytes) {
                    Ok(scd_esk) => {
                        let offset = compute_scd_bind_offset(
                            &scd_esk,
                            &main_bone_by_name,
                            &main_bind_world,
                        );
                        part_offsets.insert(part.name.clone(), offset);
                        skeleton.merge(&scd_esk);
                    }
                    Err(err) => warnings.push(format!("{scd_path}: {err}")),
                }
            }
        }
    }

    let inv_bind = skeleton.inverse_bind_matrices();
    let bone_by_name: HashMap<String, u32> = skeleton
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.clone(), i as u32))
        .collect();

    // Parse full `{code}.ean` animation bank (all clips + mirror table + embedded skeleton).
    let ean = def.ean.as_deref().and_then(|ean_path| {
        let bytes = files(ean_path)?;
        match Ean::parse(bytes) {
            Ok(bank) => Some(bank),
            Err(err) => {
                warnings.push(format!("{ean_path}: {err}"));
                None
            }
        }
    });

    let mut textures: Vec<CharaTexture> = Vec::new();
    let mut draws: Vec<CharaDraw> = Vec::new();

    for part in &def.parts {
        let Some(emd_bytes) = files(&part.emd) else {
            warnings.push(format!("missing {}", part.emd));
            continue;
        };
        let emd = match Emd::parse(emd_bytes) {
            Ok(e) => e,
            Err(err) => {
                warnings.push(format!("{}: {err}", part.emd));
                continue;
            }
        };
        let emm = part
            .emm
            .as_deref()
            .and_then(files)
            .and_then(|b| Emm::parse(b).ok());
        let emb = part
            .emb
            .as_deref()
            .and_then(files)
            .and_then(|b| Emb::parse(b).ok());
        let dyt_emb = part
            .dyt_emb
            .as_deref()
            .and_then(files)
            .and_then(|b| Emb::parse(b).ok());

        // Decode DYT[0] (the costume's base toon color ramp, sRGB).
        let dyt_tex = dyt_emb
            .as_ref()
            .and_then(|b| b.entries.first())
            .and_then(|e| dds::decode_dds(&e.data).ok())
            .map(|image| {
                textures.push(CharaTexture { image, srgb: true });
                textures.len() - 1
            });

        // Cache decoded DATA textures per index within this part's `.emb`.
        let mut emb_cache: HashMap<(u8, bool), Option<usize>> = HashMap::new();
        let part_offset = part_offsets
            .get(&part.name)
            .copied()
            .unwrap_or(Mat4::IDENTITY);
        let part_normal_mat = glam::Mat3::from_mat4(part_offset).inverse().transpose();

        for (model, mesh, sub) in emd.submeshes() {
            let mat = emm.as_ref().and_then(|e| e.find(&sub.name));
            let shader = mat.map(|m| m.shader.as_str()).unwrap_or("");
            let is_eye = shader.to_ascii_uppercase().contains("EYE");
            let dyt_band = mat
                .and_then(|m| m.param("MatScale1X"))
                .map(|p| p.as_f32())
                .unwrap_or(0.0);
            let lighting = CharaLightingParams::from_material(mat);
            let alpha_blend = mat
                .and_then(|m| m.param("AlphaBlend"))
                .map(|p| p.as_f32() >= 0.5)
                .unwrap_or(false);

            let data_slot = sub
                .texture_defs
                .first()
                .map(|t| t.texture_index)
                .unwrap_or(0);
            // Eye textures hold direct sRGB sclera/iris colors; body DATA maps hold linear masks.
            let data_tex = *emb_cache.entry((data_slot, is_eye)).or_insert_with(|| {
                emb.as_ref()
                    .and_then(|b| b.entries.get(data_slot as usize))
                    .and_then(|e| dds::decode_dds(&e.data).ok())
                    .map(|image| {
                        textures.push(CharaTexture {
                            image,
                            srgb: is_eye,
                        });
                        textures.len() - 1
                    })
            });

            let fallback_bone = bone_by_name
                .get(&mesh.name)
                .or_else(|| bone_by_name.get(&model.name))
                .copied()
                .unwrap_or(0);

            // Each triangle list carries its own local bone palette; duplicate vertices per
            // triangle list so every vertex directly stores unified skeleton bone indices.
            for tl in &sub.triangle_lists {
                let bone_map: Vec<u32> = tl
                    .bone_names
                    .iter()
                    .map(|name| bone_by_name.get(name).copied().unwrap_or(fallback_bone))
                    .collect();

                let mut verts = Vec::new();
                let mut indices = Vec::new();
                let mut remap: HashMap<u32, u32> = HashMap::new();

                for &src_idx in &tl.indices {
                    if (src_idx as usize) >= sub.vertices.len() {
                        continue;
                    }
                    let dst_idx = *remap.entry(src_idx).or_insert_with(|| {
                        let v = &sub.vertices[src_idx as usize];
                        let (bi, bw) = if bone_map.is_empty() {
                            ([fallback_bone, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
                        } else {
                            let mut idx = [0u32; 4];
                            let mut w = v.blend_weights;
                            for k in 0..4 {
                                if w[k] > 0.0 {
                                    idx[k] = bone_map
                                        .get(v.blend_indices[k] as usize)
                                        .copied()
                                        .unwrap_or(fallback_bone);
                                }
                            }
                            let sum: f32 = w.iter().sum();
                            if sum > 1e-4 {
                                for wk in &mut w {
                                    *wk /= sum;
                                }
                            } else {
                                idx[0] = fallback_bone;
                                w = [1.0, 0.0, 0.0, 0.0];
                            }
                            (idx, w)
                        };
                        let id = verts.len() as u32;
                        let pos = part_offset.transform_point3(glam::Vec3::from(v.position));
                        let norm = (part_normal_mat * glam::Vec3::from(v.normal))
                            .normalize_or(glam::Vec3::Y);
                        verts.push(SkinnedVertex {
                            position: pos.into(),
                            normal: norm.into(),
                            uv: v.uv,
                            bone_indices: bi,
                            bone_weights: bw,
                        });
                        id
                    });
                    indices.push(dst_idx);
                }

                let tri_len = indices.len() / 3 * 3;
                if tri_len >= 3 {
                    indices.truncate(tri_len);
                    draws.push(CharaDraw {
                        name: format!("{}/{}", part.name, sub.name),
                        vertices: verts,
                        indices,
                        material: CharaMaterial {
                            data_tex,
                            dyt_tex,
                            dyt_band,
                            is_eye,
                            alpha_blend,
                            lighting,
                        },
                        emm: mat.cloned(),
                    });
                }
            }
        }
    }

    let bcm = def.bcm.as_deref().and_then(|path| {
        let bytes = files(path)?;
        match crate::bcm::BcmFile::parse(bytes) {
            Ok(bcm) => Some(bcm),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    });

    let mut parse_bac = |path: Option<&str>| {
        let path = path?;
        let bytes = files(path)?;
        match crate::bac::BacFile::parse(bytes) {
            Ok(bac) => Some(bac),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    };
    let bac = parse_bac(def.bac.as_deref());
    let cmn_bac = parse_bac(def.cmn_bac.as_deref());
    let cmn_ean = def.cmn_ean.as_deref().and_then(|path| {
        let bytes = files(path)?;
        match Ean::parse(bytes) {
            Ok(bank) => Some(bank),
            Err(err) => {
                warnings.push(format!("{path}: {err}"));
                None
            }
        }
    });

    Ok(CharaAsset {
        code: def.code.clone(),
        costume: def.costume,
        skeleton,
        inv_bind,
        ean,
        bcm,
        bac,
        cmn_bac,
        cmn_ean,
        draws,
        textures,
        warnings,
    })
}

/// Computes the rigid transform mapping an SCD part's local bind space (where e.g.
/// `b_C_Head` sits at the origin in `hair_scd.esk`) into the main skeleton's bind space.
fn compute_scd_bind_offset(
    scd_esk: &Esk,
    main_by_name: &HashMap<String, usize>,
    main_bind_world: &[Mat4],
) -> Mat4 {
    let scd_bind_world = scd_esk.bind_world_matrices();

    // Prefer the shared parent bone directly hosting the new `SCD_*` physics bones.
    for bone in &scd_esk.bones {
        if main_by_name.contains_key(&bone.name) {
            continue;
        }
        if let Some(parent_idx) = bone.parent {
            let parent = &scd_esk.bones[parent_idx];
            if let Some(&main_idx) = main_by_name.get(&parent.name) {
                return main_bind_world[main_idx] * scd_bind_world[parent_idx].inverse();
            }
        }
    }

    // Fallback: last shared non-root bone in the SCD skeleton.
    for (i, bone) in scd_esk.bones.iter().enumerate().rev() {
        if bone.name != "b_C_Base" {
            if let Some(&main_idx) = main_by_name.get(&bone.name) {
                return main_bind_world[main_idx] * scd_bind_world[i].inverse();
            }
        }
    }

    Mat4::IDENTITY
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emb::{EmmMaterial, EmmParam};

    #[test]
    fn lighting_params_default_like_eva_drivers() {
        let d = CharaLightingParams::from_material(None);
        assert_eq!(d.spc_coeff, 1.0);
        assert_eq!(d.spc_power, 8.0);
        assert_eq!(d.rim_coeff, 0.0);
        assert_eq!(d.rim_power, 8.0);
        assert_eq!(d.mat_dif, [1.0; 3]);
        assert_eq!(d.mat_spc, [1.0; 3]);
    }

    #[test]
    fn lighting_params_read_emm_overrides() {
        let f = |name: &str, v: f32| EmmParam {
            name: name.into(),
            ty: 0,
            raw: v.to_bits(),
        };
        let m = EmmMaterial {
            name: "skin".into(),
            shader: "TOON_UNIF_STAIN3_DFD".into(),
            params: vec![
                f("SpcPower", 20.0),
                f("RimCoeff", 0.5),
                f("MatDifG", 0.25),
                f("matspcb", 0.75),
            ],
        };
        let p = CharaLightingParams::from_material(Some(&m));
        assert_eq!(p.spc_power, 20.0);
        assert_eq!(p.spc_coeff, 1.0);
        assert_eq!(p.rim_coeff, 0.5);
        assert_eq!(p.mat_dif, [1.0, 0.25, 1.0]);
        assert_eq!(p.mat_spc, [1.0, 1.0, 0.75]);
    }
}
