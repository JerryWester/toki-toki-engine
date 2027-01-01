//! Assembles a renderable battle stage directly from files inside a CPK archive.
//!
//! Loading happens in two phases so it works with both synchronous native file
//! access and asynchronous browser `File.slice()` reads:
//!
//! 1. Read `data/stage/<code>.map` (`#FMP`) and build a [`StageDef`] containing
//!    every placed object instance and its exact world transform (falling back to
//!    TOC discovery if a stage has no `.map`).
//! 2. Read the unique paths from [`StageDef::required_paths`] in memory and pass
//!    them to [`build_stage`] to produce a [`StageAsset`].
//!
//! Nothing is ever written to disk.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use crate::Result;
use crate::collision::{CollisionMesh, LooseBody};
use crate::cpk::CpkToc;
use crate::dds::{self, DdsImage};
use crate::emb::{Emb, Emm, EmmMaterial};
use crate::emd::{EmdSubmesh, EmdTextureDef, TextureAddress, vertex_flags};
use crate::esk::{Esk, Nsk};
use crate::fmp::{Fmp, FmpEffect, is_debris_template, is_quest_object};
use crate::spm::{Spm, SpmEntry, stage_spm_path};

/// Stage code for the Hyperbolic Time Chamber (精神と時の部屋, *Seishin to Toki no Heya*).
pub const HYPERBOLIC_TIME_CHAMBER: &str = "BFsei";

const STAGE_ROOT: &str = "data/stage";

/// Archive path to a stage's `#FMP` layout map.
pub fn map_path(code: &str) -> String {
    format!("{STAGE_ROOT}/{code}.map")
}

/// Archive path to a stage's event/spawn `#FMP` map (`VS_INIT_POS_*`, etc.).
pub fn eve_map_path(code: &str) -> String {
    format!("{STAGE_ROOT}/{code}_EVE.map")
}

/// Archive path to the places where DUAL ultimates end up (`CMB_PNT_*`).
pub fn combination_map_path(code: &str) -> String {
    format!("{STAGE_ROOT}/{code}_CMB.map")
}

/// Archive path to the places that quests use on a stage.
pub fn quest_map_path(code: &str) -> String {
    format!("{STAGE_ROOT}/{code}_QST.map")
}

/// Archive path to a stage's environment cubemap bank (glass and `ENVMAP` materials).
pub fn environment_cube_path(code: &str) -> String {
    let (dir, stem) = crate::stage_list::asset_location(code);
    format!("{STAGE_ROOT}/{dir}/{stem}ENV.emb")
}

/// Archive paths to a stage's environment toon texture, best match first. The
/// toon shaders add it to fighters by world normal (`SceneEnvToonManager`).
pub fn environment_toon_paths(code: &str) -> [String; 2] {
    const DIR: &str = "data/lighting/environment";
    [format!("{DIR}/{code}.emb"), format!("{DIR}/cmn.emb")]
}

/// Shared DynToon dynamic point-light toon ramp (`LightingInterface::SetLightingResource`,
/// bound to `ps_t14` / `Texture_ImageSamplerTemp14` on character shaders).
pub const DYN_TOON_LIGHT_PATH: &str = "data/lighting/cmn_toon/cmn.emb";

/// Named world-space spawn/event marker extracted from stage `#FMP` files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnMarker {
    pub position: [f32; 3],
    pub forward: [f32; 3],
}

/// Model groups that make up a stage's default appearance when no `#FMP` map is available.
fn is_default_model(stem: &str, code: &str, has_ema: bool) -> bool {
    let Some(rest) = stem.strip_prefix(code) else {
        return false;
    };
    if has_ema || rest.ends_with('s') || rest.ends_with("PLN") || rest.starts_with("Ref") {
        return false;
    }
    let digits = rest.strip_prefix('h').unwrap_or(rest);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// What the game does with a map object, going by its name
/// (`DBXV2.exe` 0x140268640).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageRole {
    Scenery,
    /// `REF*`: drawn only into the floor reflection.
    Reflected,
    /// `WATER*`: surfaces that show the reflection.
    Water,
}

impl StageRole {
    fn of_object(name: &str) -> Self {
        if name.starts_with("REF") {
            Self::Reflected
        } else if name.starts_with("WATER") {
            Self::Water
        } else {
            Self::Scenery
        }
    }
}

/// One placed model instance inside a stage.
#[derive(Debug, Clone)]
pub struct StageInstanceDef {
    pub name: String,
    pub nsk: String,
    pub emm: Option<String>,
    pub emb: Option<String>,
    pub transform: Mat4,
    pub role: StageRole,
}

/// A rock that can lie loose on one kind of ground. The game makes copies of it.
#[derive(Debug, Clone)]
pub struct StageRockDef {
    /// The material of the ground ([`crate::collision::CollisionTriangle::material`]).
    pub ground: u32,
    /// 0 to 2, see [`crate::fmp::FmpRock::number`].
    pub number: usize,
    pub model: StageInstanceDef,
    pub body: LooseBody,
}

/// [`StageRockDef`] with its model, which is around its own origin.
#[derive(Debug, Clone)]
pub struct StageRock {
    pub ground: u32,
    pub number: usize,
    pub body: LooseBody,
    pub draws: Vec<StageDraw>,
}

/// Archive path of the blades of grass that blow through a stage
/// (`MassiveParticlesInterface::Initialize`).
const GRASS_PATH: &str = "data/vfx/cmn/grass_tile.emb";

/// Small particles that fill a stage: snow, confetti, embers or grass.
#[derive(Debug, Clone, PartialEq)]
pub struct StageParticlesDef {
    /// Name of the preset in `XG::MassPtcl`, like `Snowfall`.
    pub preset: String,
    pub position: Vec3,
}

/// [`StageParticlesDef`] with its picture.
#[derive(Debug, Clone)]
pub struct StageParticlesAsset {
    pub def: StageParticlesDef,
    /// Four blades of grass; only `GrassFlow` has a picture.
    pub texture: Option<DdsImage>,
}

/// An effect that a map object shows for as long as the stage is there: mist,
/// the spray of waterfalls, fireflies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageEffectDef {
    pub effect: FmpEffect,
    /// Of the object that shows it.
    pub transform: Mat4,
}

/// Resolved list of placed instances and archive paths required to build a stage.
#[derive(Debug, Clone)]
pub struct StageDef {
    pub code: String,
    pub instances: Vec<StageInstanceDef>,
    /// Named spawn/event markers collected from `.map` and `_EVE.map`.
    pub markers: HashMap<String, SpawnMarker>,
    /// Solid surfaces from the `.map`; empty when the stage has none.
    pub collision: Arc<CollisionMesh>,
    pub particles: Option<StageParticlesDef>,
    pub effects: Vec<StageEffectDef>,
    pub rocks: Vec<StageRockDef>,
}

impl StageDef {
    /// Builds a stage definition from its parsed `#FMP` map file, preserving exact
    /// object positions, rotations, scales, and multiple instances (e.g. left/right props).
    pub fn from_fmp(code: &str, fmp: &Fmp) -> Self {
        let mut instances = Vec::new();

        for obj in &fmp.objects {
            // Skip quest objects and debris templates.
            if is_quest_object(&obj.name) || is_debris_template(&obj.name) {
                continue;
            }
            // Destructible FMP objects store two entities: entity 0 is the pre-fractured
            // shatter mesh (`*hNN.nsk`) and entity 1 is the intact static mesh (`*hNNs.nsk`,
            // which also includes full intact details like the hourglass falling sand).
            let Some(entity) = obj
                .entities
                .get(1)
                .filter(|e| e.visual.nsk.is_some())
                .or_else(|| obj.entities.first())
            else {
                continue;
            };
            let Some(nsk) = entity.visual.nsk.clone() else {
                continue;
            };
            let world_xform = obj.transform * entity.transform;

            instances.push(StageInstanceDef {
                name: obj.name.clone(),
                nsk,
                emm: entity.visual.emm.clone(),
                emb: entity.visual.emb.clone(),
                transform: world_xform,
                role: StageRole::of_object(&obj.name),
            });
        }

        // Rocks past the third only fly when something hits the ground, which the engine has not.
        let rocks = (fmp.rocks.iter().filter(|rock| rock.number < 3))
            .filter_map(|rock| {
                let object = fmp.objects.get(rock.object)?;
                let entity = object.entities.first()?;
                Some(StageRockDef {
                    ground: rock.ground,
                    number: rock.number,
                    model: StageInstanceDef {
                        name: object.name.clone(),
                        nsk: entity.visual.nsk.clone()?,
                        emm: entity.visual.emm.clone(),
                        emb: entity.visual.emb.clone(),
                        transform: entity.transform,
                        role: StageRole::Scenery,
                    },
                    body: rock.body.clone(),
                })
            })
            .collect();

        let mut def = Self {
            code: code.to_owned(),
            rocks,
            instances,
            markers: HashMap::new(),
            collision: Arc::clone(&fmp.collision),
            // The game has one set of these particles at a time.
            particles: fmp.objects.iter().find_map(|o| {
                Some(StageParticlesDef {
                    preset: o.particle_preset.clone()?,
                    position: o.position(),
                })
            }),
            effects: (fmp.objects.iter())
                .flat_map(|o| {
                    o.effects.iter().map(|&effect| StageEffectDef {
                        effect,
                        transform: o.transform,
                    })
                })
                .collect(),
        };
        def.add_markers_from_fmp(fmp);
        def
    }

    /// Merges all named object transforms from an `#FMP` file (such as `*_EVE.map`)
    /// into [`Self::markers`] for spawn and event positioning.
    pub fn add_markers_from_fmp(&mut self, fmp: &Fmp) {
        for obj in &fmp.objects {
            self.markers.insert(
                obj.name.clone(),
                SpawnMarker {
                    position: obj.position().into(),
                    forward: obj.forward().into(),
                },
            );
        }
    }

    /// The places for DUAL ultimates, from the file at [`combination_map_path`].
    /// Some of these files hold a copy of the stage's other objects too, which
    /// don't count.
    pub fn add_dual_places(&mut self, fmp: &Fmp) {
        for obj in &fmp.objects {
            if obj.name.starts_with("CMB_PNT_") {
                let marker = SpawnMarker {
                    position: obj.position().into(),
                    forward: obj.forward().into(),
                };
                self.markers.insert(obj.name.clone(), marker);
            }
        }
    }

    /// Fallback discovery from the CPK table of contents when no `.map` file is present.
    pub fn resolve(toc: &CpkToc, code: &str) -> Option<Self> {
        let dir = format!("{STAGE_ROOT}/{code}/");
        let exists = |p: &str| toc.find(p).is_some();

        let mut stems: Vec<String> = toc
            .with_prefix(&dir)
            .filter_map(|e| {
                e.path
                    .strip_prefix(&dir)?
                    .strip_suffix(".nsk")
                    .map(str::to_owned)
            })
            .filter(|stem| !stem.contains('/'))
            .filter(|stem| is_default_model(stem, code, exists(&format!("{dir}{stem}.ema"))))
            .collect();
        stems.sort();

        let mut instances = Vec::with_capacity(stems.len());
        let mut last_emb: Option<String> = None;
        for stem in stems {
            let emm = format!("{dir}{stem}.emm");
            let emb = format!("{dir}{stem}.emb");
            let emb = if exists(&emb) {
                last_emb = Some(emb.clone());
                Some(emb)
            } else {
                last_emb.clone()
            };
            instances.push(StageInstanceDef {
                name: stem.clone(),
                nsk: format!("{dir}{stem}.nsk"),
                emm: exists(&emm).then_some(emm),
                emb,
                transform: Mat4::IDENTITY,
                role: StageRole::Scenery,
            });
        }

        (!instances.is_empty()).then(|| Self {
            code: code.to_owned(),
            instances,
            markers: HashMap::new(),
            collision: Arc::default(),
            particles: None,
            effects: Vec::new(),
            rocks: Vec::new(),
        })
    }

    /// Unique archive paths to read, in a stable order.
    pub fn required_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for inst in (self.instances.iter()).chain(self.rocks.iter().map(|r| &r.model)) {
            for p in [Some(&inst.nsk), inst.emm.as_ref(), inst.emb.as_ref()]
                .into_iter()
                .flatten()
            {
                if !out.contains(p) {
                    out.push(p.clone());
                }
            }
        }
        out
    }

    /// Lighting and particle files to read when the archive has them; a stage
    /// without them still loads.
    pub fn optional_paths(&self) -> Vec<String> {
        let [toon, common_toon] = environment_toon_paths(&self.code);
        let mut paths = vec![
            stage_spm_path(&self.code),
            environment_cube_path(&self.code),
            toon,
            common_toon,
            DYN_TOON_LIGHT_PATH.to_owned(),
        ];
        if self.has_grass() {
            paths.push(GRASS_PATH.to_owned());
        }
        paths
    }

    fn has_grass(&self) -> bool {
        self.particles
            .as_ref()
            .is_some_and(|p| p.preset == "GrassFlow")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Opaque,
    AlphaTest,
    AlphaBlend,
    /// `AlphaBlendType` 1: `src * src_alpha + dst`.
    Additive,
    /// `AlphaBlendType` 2: `dst - src * src_alpha` (Eva `BLEND_SUB`).
    Subtract,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageMaterial {
    /// Index into [`StageAsset::textures`].
    pub albedo: Option<usize>,
    pub lightmap: Option<usize>,
    pub blend: BlendMode,
    /// Alpha test reference for [`BlendMode::AlphaTest`]: pixels pass when
    /// `alpha >= alpha_test_ref` (see [`alpha_test_reference`]).
    pub alpha_test_ref: f32,
    pub opacity: f32,
    pub uv_tile: [f32; 2],
    pub uv2_tile: [f32; 2],
    /// UV scroll speed (units per second).
    pub uv_scroll: [f32; 2],
    pub use_vertex_color: bool,
    pub role: StageRole,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub uv2: [f32; 2],
    pub tangent: [f32; 3],
    pub color: [u8; 4],
}

/// A texture together with its intended GPU color space.
#[derive(Debug, Clone)]
pub struct StageTexture {
    pub image: DdsImage,
    pub srgb: bool,
}

/// One texture slot of a stage draw, as the game's shaders sample it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageTextureSlot {
    /// Index into [`StageAsset::textures`]; `None` when it could not be decoded.
    pub texture: Option<usize>,
    pub address_u: TextureAddress,
    pub address_v: TextureAddress,
    pub tile: [f32; 2],
}

/// What the renderer needs to draw with the game's own shader.
#[derive(Debug, Clone)]
pub struct StageGameMaterial {
    pub emm: EmmMaterial,
    /// The submesh's textures, in slot order (`Texture_ImageSampler0`, ...).
    pub slots: Vec<StageTextureSlot>,
}

/// A stage's lighting files.
#[derive(Debug, Clone, Default)]
pub struct StageLighting {
    /// The first entry of the stage's `.spm`.
    pub scene: Option<SpmEntry>,
    /// Texture the toon shaders add to fighters (two rows, by world normal).
    pub environment_toon: Option<DdsImage>,
    /// Shared DynToon light ramp (`data/lighting/cmn_toon/cmn.emb`) bound to `ps_t14`.
    pub dyn_toon_light: Option<DdsImage>,
    /// Faces of the environment cubemap.
    pub environment_cube: Option<Vec<DdsImage>>,
}

/// A single draw: world-space geometry with one material.
#[derive(Debug, Clone)]
pub struct StageDraw {
    pub name: String,
    pub vertices: Vec<StageVertex>,
    pub indices: Vec<u32>,
    pub material: StageMaterial,
    /// The `.emm` material and textures behind `material`, when there is one.
    pub game: Option<StageGameMaterial>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

/// A fully assembled, renderer-agnostic stage.
#[derive(Debug, Clone)]
pub struct StageAsset {
    pub code: String,
    pub draws: Vec<StageDraw>,
    pub textures: Vec<StageTexture>,
    pub markers: HashMap<String, SpawnMarker>,
    pub lighting: StageLighting,
    pub collision: Arc<CollisionMesh>,
    pub particles: Option<StageParticlesAsset>,
    pub effects: Vec<StageEffectDef>,
    pub rocks: Vec<StageRock>,
    pub warnings: Vec<String>,
}

impl StageAsset {
    /// Height of the highest solid above-ground surface directly below `(x, y_max, z)`.
    pub fn ground_height_at(&self, x: f32, z: f32, y_max: f32) -> Option<f32> {
        let origin = Vec3::new(x, y_max, z);
        let mut best: Option<f32> = None;
        for draw in self.draws.iter().filter(|d| {
            d.material.role == StageRole::Scenery
                && matches!(d.material.blend, BlendMode::Opaque | BlendMode::AlphaTest)
                && x >= d.bounds_min[0]
                && x <= d.bounds_max[0]
                && z >= d.bounds_min[2]
                && z <= d.bounds_max[2]
        }) {
            for tri in draw.indices.as_chunks::<3>().0 {
                let p = |i: u32| Vec3::from(draw.vertices[i as usize].position);
                if let Some(t) = ray_down_triangle(origin, p(tri[0]), p(tri[1]), p(tri[2])) {
                    let y = y_max - t;
                    if best.is_none_or(|b| y > b) {
                        best = Some(y);
                    }
                }
            }
        }
        best
    }

    pub fn triangle_count(&self) -> usize {
        self.draws.iter().map(|d| d.indices.len() / 3).sum()
    }

    /// Samples the highest walkable (solid above-ground) surface on a regular XZ grid.
    pub fn sample_heights(
        &self,
        min_x: f32,
        min_z: f32,
        cell: f32,
        cols: usize,
        rows: usize,
        y_max: f32,
    ) -> Vec<Option<f32>> {
        let mut bins: Vec<Vec<[Vec3; 3]>> = vec![Vec::new(); cols * rows];
        let to_cell = |v: f32, min: f32, n: usize| -> Option<usize> {
            let c = ((v - min) / cell).floor();
            (c >= 0.0 && (c as usize) < n).then_some(c as usize)
        };
        for draw in self.draws.iter().filter(|d| {
            d.material.role == StageRole::Scenery
                && matches!(d.material.blend, BlendMode::Opaque | BlendMode::AlphaTest)
        }) {
            for tri in draw.indices.as_chunks::<3>().0 {
                let t = [0, 1, 2].map(|k| Vec3::from(draw.vertices[tri[k] as usize].position));
                if t.iter().all(|p| p.y > y_max) {
                    continue;
                }
                let (lo_x, hi_x) = (
                    t[0].x.min(t[1].x).min(t[2].x),
                    t[0].x.max(t[1].x).max(t[2].x),
                );
                let (lo_z, hi_z) = (
                    t[0].z.min(t[1].z).min(t[2].z),
                    t[0].z.max(t[1].z).max(t[2].z),
                );
                let cx0 = to_cell(lo_x.max(min_x), min_x, cols);
                let cx1 = to_cell(hi_x.min(min_x + cell * cols as f32 - 1e-3), min_x, cols);
                let cz0 = to_cell(lo_z.max(min_z), min_z, rows);
                let cz1 = to_cell(hi_z.min(min_z + cell * rows as f32 - 1e-3), min_z, rows);
                let (Some(cx0), Some(cx1), Some(cz0), Some(cz1)) = (cx0, cx1, cz0, cz1) else {
                    continue;
                };
                for cz in cz0..=cz1 {
                    for cx in cx0..=cx1 {
                        bins[cz * cols + cx].push(t);
                    }
                }
            }
        }

        let mut out = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            for c in 0..cols {
                let x = min_x + (c as f32 + 0.5) * cell;
                let z = min_z + (r as f32 + 0.5) * cell;
                let origin = Vec3::new(x, y_max, z);
                let best = bins[r * cols + c]
                    .iter()
                    .filter_map(|t| ray_down_triangle(origin, t[0], t[1], t[2]))
                    .map(|t| y_max - t)
                    .fold(None, |acc: Option<f32>, y| {
                        Some(acc.map_or(y, |a| a.max(y)))
                    });
                out.push(best);
            }
        }
        out
    }
}

/// Distance along `-Y` from `origin` to the triangle, if hit.
fn ray_down_triangle(origin: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let dir = Vec3::NEG_Y;
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then_some(t)
}

fn bone_world_matrices(esk: &Esk) -> Vec<Mat4> {
    let mut world: Vec<Option<Mat4>> = vec![None; esk.bones.len()];
    fn resolve(i: usize, esk: &Esk, world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
        if let Some(m) = world[i] {
            return m;
        }
        let b = &esk.bones[i];
        let r = &b.relative;
        let local = Mat4::from_scale_rotation_translation(
            Vec3::new(r.scale[0], r.scale[1], r.scale[2]),
            Quat::from_xyzw(r.rotation[0], r.rotation[1], r.rotation[2], r.rotation[3]).normalize(),
            Vec3::new(r.position[0], r.position[1], r.position[2]),
        );
        let m = match b.parent {
            Some(p) if depth < 256 => resolve(p, esk, world, depth + 1) * local,
            _ => local,
        };
        world[i] = Some(m);
        m
    }
    (0..esk.bones.len())
        .map(|i| resolve(i, esk, &mut world, 0))
        .collect()
}

fn classify_material(mat: Option<&EmmMaterial>) -> (BlendMode, f32) {
    let Some(mat) = mat else {
        return (BlendMode::Opaque, 1.0);
    };
    let shader = mat.shader.as_str();
    let p = |n: &str| mat.param(n).map(|p| p.as_f32());
    let alpha_blend = p("AlphaBlend").unwrap_or(0.0) >= 0.5;

    if shader.to_ascii_lowercase().contains("glass") {
        // Glass_TransTex is translucent only when AlphaBlend=1 (e.g. hourglass glass);
        // opaque glowing orbs (blueball) omit AlphaBlend.
        return if alpha_blend {
            (BlendMode::AlphaBlend, 0.38)
        } else {
            (BlendMode::Opaque, 1.0)
        };
    }
    if alpha_blend {
        // Eva::EmMaterial::BeginContext: type 0 alpha, 1 additive, 2 subtractive.
        let mode = match p("AlphaBlendType").unwrap_or(0.0) as i32 {
            1 => BlendMode::Additive,
            2 => BlendMode::Subtract,
            _ => BlendMode::AlphaBlend,
        };
        let scale_a = if shader.contains("Emission") {
            p("MatScale0W").unwrap_or(1.0).clamp(0.0, 1.0)
        } else {
            p("MatCol0A").unwrap_or(1.0).clamp(0.0, 1.0)
        };
        return (mode, scale_a);
    }
    if shader.contains("_PT") || p("AlphaTest").unwrap_or(0.0) > 0.0 {
        return (BlendMode::AlphaTest, 1.0);
    }
    (BlendMode::Opaque, 1.0)
}

/// The alpha test reference of a material, in `0..=1`.
///
/// `Eva::EmMaterial::copyMaterialParam` turns an `AlphaTest` context parameter into
/// "alpha test on, reference = value" (a byte), and `BeginContext` passes pixels
/// whose alpha is `>=` that reference out of 255. Punch-through (`_PT`) shaders
/// without the parameter keep the engine's previous 0.5 cut-off.
pub fn alpha_test_reference(mat: Option<&EmmMaterial>) -> f32 {
    mat.and_then(|m| m.param("AlphaTest"))
        .map(|p| (p.as_f32().clamp(0.0, 255.0) as u8) as f32 / 255.0)
        .unwrap_or(0.5)
}

struct TextureCache<'a> {
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    banks: HashMap<String, Option<Emb>>,
    decoded: HashMap<(String, u8, bool), Option<usize>>,
    textures: Vec<StageTexture>,
    warnings: Vec<String>,
}

impl TextureCache<'_> {
    fn get(&mut self, emb_path: &str, def: &EmdTextureDef, srgb: bool) -> Option<usize> {
        let key = (emb_path.to_owned(), def.texture_index, srgb);
        if let Some(hit) = self.decoded.get(&key) {
            return *hit;
        }
        let files = self.files;
        let bank = self
            .banks
            .entry(emb_path.to_owned())
            .or_insert_with(|| files(emb_path).and_then(|b| Emb::parse(b).ok()));
        let result = bank
            .as_ref()
            .and_then(|b| b.entries.get(def.texture_index as usize))
            .and_then(|entry| match dds::read_dds(&entry.data) {
                Ok(image) => {
                    self.textures.push(StageTexture { image, srgb });
                    Some(self.textures.len() - 1)
                }
                Err(err) => {
                    self.warnings
                        .push(format!("{emb_path}[{}]: {err}", def.texture_index));
                    None
                }
            });
        self.decoded.insert(key, result);
        result
    }

    /// The texture in whichever colour space it was already decoded for; the
    /// game's shaders read the raw values either way.
    fn get_raw(&mut self, emb_path: &str, def: &EmdTextureDef) -> Option<usize> {
        let linear = (emb_path.to_owned(), def.texture_index, false);
        let srgb = !matches!(self.decoded.get(&linear), Some(Some(_)));
        self.get(emb_path, def, srgb)
    }
}

/// Reads the files of [`StageLighting`] for the stage `code`. Those that are
/// missing or broken go to `warnings`.
pub fn build_lighting<'a>(
    code: &str,
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    warnings: &mut Vec<String>,
) -> StageLighting {
    let mut read = |path: &str| -> Option<&'a [u8]> {
        let bytes = files(path);
        if bytes.is_none() {
            warnings.push(format!("no {path}"));
        }
        bytes
    };
    let spm_path = stage_spm_path(code);
    let spm = read(&spm_path).map(Spm::parse);
    let toon = environment_toon_paths(code)
        .iter()
        .find_map(|p| files(p))
        .map(first_image);
    let dyn_toon = files(DYN_TOON_LIGHT_PATH).map(first_image);
    let cube = files(&environment_cube_path(code)).map(|b| {
        let bank = Emb::parse(b)?;
        let entry = bank
            .entries
            .first()
            .ok_or(crate::FormatError::Unsupported("empty #EMB"))?;
        dds::read_dds_cube(&entry.data)
    });

    let mut keep = |what: &str, err: crate::FormatError| warnings.push(format!("{what}: {err}"));
    let scene = spm.and_then(|r| r.map_err(|e| keep(&spm_path, e)).ok());
    StageLighting {
        scene: scene.and_then(|s| s.entries.into_iter().next()),
        environment_toon: toon
            .and_then(|r| r.map_err(|e| keep("environment toon texture", e)).ok()),
        dyn_toon_light: dyn_toon.and_then(|r| r.map_err(|e| keep("DynToon light texture", e)).ok()),
        environment_cube: cube.and_then(|r| r.map_err(|e| keep("environment cubemap", e)).ok()),
    }
}

/// The first texture of an `#EMB` bank.
fn first_image(bytes: &[u8]) -> Result<DdsImage> {
    let bank = Emb::parse(bytes)?;
    let entry = bank
        .entries
        .first()
        .ok_or(crate::FormatError::Unsupported("empty #EMB"))?;
    dds::read_dds(&entry.data)
}

/// Builds a [`StageAsset`] from the files listed by [`StageDef::required_paths`].
pub fn build_stage<'a>(
    def: &StageDef,
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
) -> Result<StageAsset> {
    let mut cache = TextureCache {
        files,
        banks: HashMap::new(),
        decoded: HashMap::new(),
        textures: Vec::new(),
        warnings: Vec::new(),
    };
    let mut parsed_nsks: HashMap<String, Option<Nsk>> = HashMap::new();
    let mut parsed_emms: HashMap<String, Option<Emm>> = HashMap::new();
    let mut build_model = |inst: &StageInstanceDef| {
        let mut draws = Vec::new();
        let nsk = parsed_nsks.entry(inst.nsk.clone()).or_insert_with(|| {
            let Some(bytes) = files(&inst.nsk) else {
                cache.warnings.push(format!("missing {}", inst.nsk));
                return None;
            };
            match Nsk::parse(bytes) {
                Ok(n) => Some(n),
                Err(err) => {
                    cache.warnings.push(format!("{}: {err}", inst.nsk));
                    None
                }
            }
        });
        let Some(nsk) = nsk.as_ref() else {
            return draws;
        };

        let emm = inst.emm.as_ref().and_then(|emm_path| {
            parsed_emms
                .entry(emm_path.clone())
                .or_insert_with(|| files(emm_path).and_then(|b| Emm::parse(b).ok()))
                .as_ref()
        });

        let bones = bone_world_matrices(&nsk.skeleton);
        let bone_by_name: HashMap<&str, usize> = nsk
            .skeleton
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.as_str(), i))
            .collect();

        for emd_model in &nsk.emd.models {
            for mesh in &emd_model.meshes {
                let bone_xform = bone_by_name
                    .get(mesh.name.as_str())
                    .or_else(|| bone_by_name.get(emd_model.name.as_str()))
                    .map(|&i| bones[i])
                    .unwrap_or(Mat4::IDENTITY);
                let world_xform = inst.transform * bone_xform;

                for sub in &mesh.submeshes {
                    let material = emm.and_then(|e| e.find(&sub.name));
                    if let Some(d) = build_draw(
                        sub,
                        material,
                        world_xform,
                        inst.emb.as_deref(),
                        inst.role,
                        &mut cache,
                    ) {
                        draws.push(d);
                    }
                }
            }
        }
        draws
    };
    let draws: Vec<StageDraw> = def.instances.iter().flat_map(&mut build_model).collect();
    let rocks = (def.rocks.iter())
        .map(|rock| StageRock {
            ground: rock.ground,
            number: rock.number,
            body: rock.body.clone(),
            draws: build_model(&rock.model),
        })
        .collect();

    let mut warnings = cache.warnings;
    let lighting = build_lighting(&def.code, files, &mut warnings);
    let grass = def.has_grass().then(|| match files(GRASS_PATH) {
        Some(bytes) => first_image(bytes)
            .map_err(|e| warnings.push(format!("{GRASS_PATH}: {e}")))
            .ok(),
        None => {
            warnings.push(format!("no {GRASS_PATH}"));
            None
        }
    });
    Ok(StageAsset {
        code: def.code.clone(),
        draws,
        textures: cache.textures,
        markers: def.markers.clone(),
        lighting,
        collision: Arc::clone(&def.collision),
        particles: def.particles.clone().map(|def| StageParticlesAsset {
            def,
            texture: grass.flatten(),
        }),
        effects: def.effects.clone(),
        rocks,
        warnings,
    })
}

/// UV repeat of a texture slot; zero means "not set".
fn tile_of(d: &EmdTextureDef) -> [f32; 2] {
    [d.tile_u, d.tile_v].map(|t| if t == 0.0 { 1.0 } else { t })
}

fn build_draw(
    sub: &EmdSubmesh,
    material: Option<&EmmMaterial>,
    transform: Mat4,
    emb_path: Option<&str>,
    role: StageRole,
    cache: &mut TextureCache<'_>,
) -> Option<StageDraw> {
    let in_range = |t: &&[u32; 3]| t.iter().all(|&i| (i as usize) < sub.vertices.len());
    let triangles = || {
        sub.triangle_lists
            .iter()
            .flat_map(|t| t.indices.as_chunks::<3>().0)
    };
    let indices: Vec<u32> = triangles().filter(in_range).flatten().copied().collect();
    let dropped = triangles().count() - indices.len() / 3;
    if dropped > 0 {
        cache.warnings.push(format!(
            "{}: {dropped} triangles use vertices that do not exist",
            sub.name
        ));
    }
    if indices.is_empty() {
        return None;
    }

    let normal_m = glam::Mat3::from_mat4(transform).inverse().transpose();
    let mut bmin = [f32::MAX; 3];
    let mut bmax = [f32::MIN; 3];
    let vertices: Vec<StageVertex> = sub
        .vertices
        .iter()
        .map(|v| {
            let p = transform.transform_point3(Vec3::from(v.position));
            for k in 0..3 {
                bmin[k] = bmin[k].min(p[k]);
                bmax[k] = bmax[k].max(p[k]);
            }
            let n = (normal_m * Vec3::from(v.normal)).normalize_or(Vec3::Y);
            StageVertex {
                position: p.into(),
                normal: n.into(),
                uv: v.uv,
                uv2: v.uv2,
                tangent: transform
                    .transform_vector3(Vec3::from(v.tangent))
                    .normalize_or(Vec3::X)
                    .into(),
                color: v.color,
            }
        })
        .collect();

    let (blend, opacity) = classify_material(material);

    let shader = material.map(|m| m.shader.as_str()).unwrap_or("");
    let defs = &sub.texture_defs;
    let is_glass = shader.to_ascii_lowercase().contains("glass");
    let has_uv2 = sub.vertex_flags & vertex_flags::TEX2_UV != 0;

    // Glass_TransTex stores the reflection cubemap in slot 0 and the 2D color/translucency
    // map in slot 1.
    let albedo_def = if is_glass {
        defs.get(1).or_else(|| defs.first())
    } else {
        defs.first()
    };

    let lightmap_def = if shader.contains("MUV") && has_uv2 {
        defs.get(1)
    } else {
        None
    };

    let albedo = emb_path
        .zip(albedo_def)
        .and_then(|(p, d)| cache.get(p, d, true))
        .or_else(|| {
            // If slot 0 was an unsupported cubemap, fall back to slot 1.
            emb_path
                .zip(defs.get(1))
                .and_then(|(p, d)| cache.get(p, d, true))
        });

    // The game multiplies the raw texture values, so decoding both as sRGB
    // gives the same product in linear space.
    let lightmap = emb_path
        .zip(lightmap_def)
        .and_then(|(p, d)| cache.get(p, d, true));

    let game = material.map(|m| StageGameMaterial {
        emm: m.clone(),
        slots: defs
            .iter()
            .map(|d| StageTextureSlot {
                texture: emb_path.and_then(|p| cache.get_raw(p, d)),
                address_u: d.address_u(),
                address_v: d.address_v(),
                tile: tile_of(d),
            })
            .collect(),
    });

    let scroll = material
        .map(|m| {
            [
                m.param("TexScrl0U").map(|p| p.as_f32()).unwrap_or(0.0),
                m.param("TexScrl0V").map(|p| p.as_f32()).unwrap_or(0.0),
            ]
        })
        .unwrap_or([0.0; 2]);

    let tile = |d: Option<&EmdTextureDef>| d.map(tile_of).unwrap_or([1.0; 2]);

    Some(StageDraw {
        name: sub.name.clone(),
        vertices,
        indices,
        material: StageMaterial {
            albedo,
            lightmap,
            blend,
            alpha_test_ref: alpha_test_reference(material),
            opacity,
            uv_tile: tile(albedo_def),
            uv2_tile: tile(lightmap_def),
            // The shaders add `seconds * U` and subtract `seconds * V`.
            uv_scroll: [scroll[0], -scroll[1]],
            use_vertex_color: sub.vertex_flags & vertex_flags::COLOR != 0,
            role,
        },
        game,
        bounds_min: bmin,
        bounds_max: bmax,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_names_set_their_role() {
        for (name, role) in [
            ("REF00", StageRole::Reflected),
            ("WATER", StageRole::Water),
            ("WATER01", StageRole::Water),
            ("BG_REF", StageRole::Scenery),
            ("hn00", StageRole::Scenery),
        ] {
            assert_eq!(StageRole::of_object(name), role, "{name}");
        }
    }

    fn emm_material(shader: &str, params: &[(&str, u32, u32)]) -> EmmMaterial {
        EmmMaterial {
            name: "m".into(),
            shader: shader.into(),
            params: params
                .iter()
                .map(|&(name, ty, raw)| crate::emb::EmmParam {
                    name: name.into(),
                    ty,
                    raw,
                })
                .collect(),
        }
    }

    #[test]
    fn alpha_test_reference_follows_eva_byte_compare() {
        let m = emm_material("U2_MUV_PT", &[("AlphaTest", 1, 128)]);
        assert_eq!(alpha_test_reference(Some(&m)), 128.0 / 255.0);
        let zero = emm_material("U2_MUV_PT", &[("AlphaTest", 1, 0)]);
        assert_eq!(alpha_test_reference(Some(&zero)), 0.0);
        let none = emm_material("U2_MUV_PT", &[]);
        assert_eq!(alpha_test_reference(Some(&none)), 0.5);
    }

    #[test]
    fn alpha_blend_type_two_is_subtractive() {
        let m = emm_material("T1_SUB", &[("AlphaBlend", 1, 1), ("AlphaBlendType", 1, 2)]);
        assert_eq!(classify_material(Some(&m)).0, BlendMode::Subtract);
        let add = emm_material("T1_ADD", &[("AlphaBlend", 1, 1), ("AlphaBlendType", 1, 1)]);
        assert_eq!(classify_material(Some(&add)).0, BlendMode::Additive);
    }

    #[test]
    fn leaves_quest_objects_out() {
        let object = |name: &str| crate::fmp::FmpObject {
            name: name.into(),
            flags: 1,
            transform: Mat4::IDENTITY,
            entities: vec![crate::fmp::FmpEntity {
                visual: crate::fmp::FmpVisual {
                    name: String::new(),
                    flags: 0,
                    nsk: Some("data/stage/COM/COMa02.nsk".into()),
                    emb: None,
                    emm: None,
                    ema: None,
                },
                transform: Mat4::IDENTITY,
            }],
            particle_preset: None,
            effects: Vec::new(),
        };
        let fmp = Fmp {
            objects: [
                "bnBFcel00",
                "GATE_to_BFkoh",
                "GATE_EXP_IN",
                "GBBGATE_to_BFtwh",
                "QUEST_DB_COLLECT",
                "hRISAN_Worm_Hole_0",
                "FragmentsF03_conc00",
                "Scatter Fragments01",
            ]
            .map(object)
            .into(),
            nsk_paths: Vec::new(),
            emb_paths: Vec::new(),
            emm_paths: Vec::new(),
            ema_paths: Vec::new(),
            rocks: Vec::new(),
            collision: Arc::default(),
        };
        let def = StageDef::from_fmp("BFcel", &fmp);
        let names: Vec<_> = def.instances.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["bnBFcel00", "Scatter Fragments01"]);
        // Their positions stay available, as for any other named object.
        assert!(def.markers.contains_key("GBBGATE_to_BFtwh"));
    }

    #[test]
    fn filters_default_models() {
        let code = HYPERBOLIC_TIME_CHAMBER;
        assert!(is_default_model("BFsei01", code, false));
        assert!(is_default_model("BFseih87", code, false));
        assert!(!is_default_model("BFseih87s", code, false));
        assert!(!is_default_model("BFsei01PLN", code, false));
        assert!(!is_default_model("BFseiRef00", code, false));
        assert!(!is_default_model("BFseih88", code, true));
        assert!(!is_default_model("AFnmc01", code, false));
    }

    #[test]
    fn ray_hits_flat_triangle() {
        let t = ray_down_triangle(
            Vec3::new(0.0, 10.0, 0.0),
            Vec3::new(-1.0, 2.0, -1.0),
            Vec3::new(1.0, 2.0, -1.0),
            Vec3::new(0.0, 2.0, 1.0),
        );
        assert!((t.unwrap() - 8.0).abs() < 1e-5);
    }
}
