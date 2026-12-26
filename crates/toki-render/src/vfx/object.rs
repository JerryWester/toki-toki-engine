//! `#EMO` + `#EMA` VFX object runtime (`xgcore/Eva/EmObject.cpp`, `EmMotion.cpp`,
//! `DBXV2/Game/Vfx/Object.cpp`).
//!
//! Evaluates `.obj.ema` node TRS animations and `.mat.ema` material color/UV
//! animations (such as `AuraLoop_B.emo` + `AuraLoop_B.obj.ema` + `.mat.ema`),
//! outputting `VfxVertex` geometry and per-material `MaterialAnimOverrides`.

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3};
use toki_formats::eepk::flags24;
use toki_formats::ema::EmaFile;
use toki_formats::emo::EmoFile;

use crate::game_shader::MaterialAnimOverrides;
use crate::vfx::VfxVertex;
use crate::vfx::effect::EffectTransform;

/// Parsed CPU-side VFX object resource (`.emo` + optional `.obj.ema` / `.mat.ema`).
#[derive(Debug, Clone)]
pub struct EmoResource {
    pub emo: Arc<EmoFile>,
    pub obj_motion: Option<Arc<EmaFile>>,
    pub mat_motion: Option<Arc<EmaFile>>,
    pub material_names: Vec<String>,
    pub emm: Option<toki_formats::emb::Emm>,
}

/// One live `#EMO` VFX instance (`XG::Game::Vfx::Object`).
pub struct ObjectInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    pub resource_index: usize,
    pub transform: EffectTransform,
    pub resource: Arc<EmoResource>,
    pub motion_id: usize,
    pub frame: f32,
    pub max_frame: f32,
    pub finished: bool,
}

impl ObjectInstance {
    pub fn new(
        effect_id: u32,
        package_key: (i16, i32),
        resource_index: usize,
        transform: EffectTransform,
        resource: Arc<EmoResource>,
    ) -> Self {
        let motion_id = transform.entry.motion_id as usize;
        let obj_len = resource
            .obj_motion
            .as_ref()
            .and_then(|m| m.motion(motion_id).or_else(|| m.motion(0)))
            .map_or(0.0, |m| m.frame_count.saturating_sub(1) as f32);
        let mat_len = resource
            .mat_motion
            .as_ref()
            .and_then(|m| m.motion(motion_id).or_else(|| m.motion(0)))
            .map_or(0.0, |m| m.frame_count.saturating_sub(1) as f32);
        let max_frame = obj_len.max(mat_len).max(1.0);
        Self {
            effect_id,
            package_key,
            resource_index,
            transform,
            resource,
            motion_id,
            frame: 0.0,
            max_frame,
            finished: false,
        }
    }

    pub fn update(&mut self, step: f32) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        if step <= 0.0 {
            return;
        }
        self.frame += step;
        let looped = (self.transform.flags_24 & flags24::LOOP) != 0;
        if looped {
            let ls = self.transform.entry.loop_start.max(0) as f32;
            let le = self.transform.entry.loop_end.max(0) as f32;
            let end = if ls < le { le } else { self.max_frame };
            let start = if ls < le { ls } else { 0.0 };
            if self.frame >= end && end > start {
                self.frame = start + (self.frame - start) % (end - start);
            }
        } else if self.frame > self.max_frame {
            self.finished = true;
        }
    }

    pub fn elapsed_normalized(&self) -> f32 {
        if self.max_frame > 0.0 {
            (self.frame / self.max_frame).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Evaluates `.obj.ema` node world matrices for the current frame,
    /// matching `EmObject::clmMain` and `EmMotion::efcMark`.
    pub fn evaluate_nodes(&self) -> Vec<Mat4> {
        let emo = &self.resource.emo;
        let count = emo.nodes.len();
        if count == 0 {
            return Vec::new();
        }

        // Rest-pose TRS from `EMO_NODE::matrix` (`EmObjectShared` constructor).
        let mut rest_pos = Vec::with_capacity(count);
        let mut rest_rot = Vec::with_capacity(count);
        for n in &emo.nodes {
            let (_, q, t) = n.local_matrix.to_scale_rotation_translation();
            rest_pos.push(t);
            rest_rot.push(q);
        }

        // Animated per-node TRS & `EmObjectValue::flags` (`EmMotion::efcMark`):
        // bits 0/1/2 = local pos/rot/scale set; bits 16/17/18 = base-space (do not inherit parent).
        let mut val_pos = vec![Vec3::ZERO; count];
        let mut val_rot = vec![Vec3::ZERO; count];
        let mut val_scale = vec![Vec3::ONE; count];
        let mut val_flags = vec![0u32; count];

        if let Some(ema) = &self.resource.obj_motion
            && let Some(mot) = ema.motion(self.motion_id).or_else(|| ema.motion(0))
        {
            let node_map: Vec<Option<usize>> = if ema.node_names.is_empty() {
                (0..count).map(Some).collect()
            } else {
                ema.node_names
                    .iter()
                    .map(|name| {
                        emo.nodes
                            .iter()
                            .position(|n| n.name.eq_ignore_ascii_case(name))
                    })
                    .collect()
            };

            for track in &mot.tracks {
                let ti = track.target_index as usize;
                let Some(ni) = node_map
                    .get(ti)
                    .copied()
                    .flatten()
                    .or_else(|| (ti < count).then_some(ti))
                else {
                    continue;
                };
                let Some(val) = track.evaluate(self.frame) else {
                    continue;
                };
                let axis = track.axis as usize;
                if axis >= 3 {
                    continue;
                }
                let bit = if track.relative { 0x10000u32 } else { 1u32 } << track.component;
                val_flags[ni] |= bit;
                match track.component {
                    0 => val_pos[ni][axis] = val,
                    1 => val_rot[ni][axis] = val,
                    2 => val_scale[ni][axis] = val,
                    _ => {}
                }
            }
        }

        // Exact `EmObject::clmMain` hierarchy evaluation.
        let mut trs_pos = vec![Vec3::ZERO; count];
        let mut trs_rot = vec![Quat::IDENTITY; count];
        let mut trs_scale = vec![Vec3::ONE; count];
        let mut world = vec![Mat4::IDENTITY; count];

        for i in 0..count {
            let f = val_flags[i];
            let mut t = if (f & 0x10001) != 0 {
                val_pos[i]
            } else {
                rest_pos[i]
            };
            let mut r = if (f & 0x20002) != 0 {
                // `EmQuat::FromEuler(x, y, z)` (`EmQuatMath.h`) = `q_z * q_y * q_x` (`EulerRot::ZYX`).
                Quat::from_euler(
                    EulerRot::ZYX,
                    val_rot[i].z.to_radians(),
                    val_rot[i].y.to_radians(),
                    val_rot[i].x.to_radians(),
                )
            } else {
                rest_rot[i]
            };
            let mut s = if (f & 0x40004) != 0 {
                val_scale[i]
            } else {
                Vec3::ONE
            };

            let p = emo.nodes[i].parent;
            if p >= 0 && (p as usize) < i {
                let pi = p as usize;
                if (f & 0x10000) == 0 {
                    t = world[pi].transform_point3(t);
                }
                if (f & 0x20000) == 0 {
                    r = trs_rot[pi] * r;
                }
                if (f & 0x40000) == 0 {
                    s *= trs_scale[pi];
                }
            }
            trs_pos[i] = t;
            trs_rot[i] = r;
            trs_scale[i] = s;
            world[i] = Mat4::from_scale_rotation_translation(s, r, t);
        }
        world
    }

    /// Evaluates `.mat.ema` (`EmMaterialValue`) overrides for a material name.
    pub fn evaluate_material_anim(&self, material_name: &str) -> MaterialAnimOverrides {
        let mut ov = MaterialAnimOverrides::default();
        let Some(ema) = &self.resource.mat_motion else {
            return ov;
        };
        let Some(mot) = ema.motion(self.motion_id).or_else(|| ema.motion(0)) else {
            return ov;
        };
        let target_idx = ema
            .node_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(material_name))
            .or_else(|| {
                self.resource
                    .material_names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(material_name))
            });
        let Some(target_idx) = target_idx else {
            return ov;
        };

        let emm_mat = self
            .resource
            .emm
            .as_ref()
            .and_then(|e| e.find(material_name));
        let base_color = |ci: usize| -> [f32; 4] {
            let p = |suffix: &str| {
                emm_mat
                    .and_then(|m| m.param(&format!("MatCol{ci}{suffix}")))
                    .map_or(1.0, |v| v.as_f32())
            };
            [p("R"), p("G"), p("B"), p("A")]
        };
        let base_scroll = |si: usize| -> [f32; 2] {
            let p = |suffix: &str| {
                emm_mat
                    .and_then(|m| m.param(&format!("TexScrl{si}{suffix}")))
                    .map_or(0.0, |v| v.as_f32())
            };
            [p("U"), p("V")]
        };

        for track in &mot.tracks {
            if track.target_index as usize != target_idx {
                continue;
            }
            let Some(val) = track.evaluate(self.frame) else {
                continue;
            };
            let axis = track.axis as usize;
            match track.component {
                // `EmMaterialValue::color[0..4]` (components 0..3)
                c @ 0..=3 if axis < 4 => {
                    let ci = c as usize;
                    let slot = ov.colors[ci].get_or_insert_with(|| base_color(ci));
                    slot[axis] = val;
                }
                // `EmMaterialValue::uv_offset[0..4]` (components 4..7)
                c @ 4..=7 if axis < 2 => {
                    let si = (c - 4) as usize;
                    let slot = ov.uv_scrolls[si].get_or_insert_with(|| base_scroll(si));
                    slot[axis] = val;
                }
                _ => {}
            }
        }
        ov
    }

    /// Builds world-space `VfxVertex` geometry per mesh draw call.
    pub fn build_meshes(&self) -> Vec<ObjectDrawBatch> {
        if !self.transform.visible || self.finished {
            return Vec::new();
        }
        let emo = &self.resource.emo;
        let nodes = self.evaluate_nodes();
        let palette: Vec<Mat4> = nodes
            .iter()
            .enumerate()
            .map(|(i, w)| {
                emo.nodes
                    .get(i)
                    .and_then(|n| n.inverse_bind)
                    .map_or(*w, |ib| *w * ib)
            })
            .collect();

        let alpha = self.transform.alpha;
        let mut out = Vec::new();

        for group in &emo.model_groups {
            // Default active model per group is index 0 (`EmObject::m_model_ids`).
            let Some(Some(model)) = group.models.first() else {
                continue;
            };
            let attach_mat = if model.node_index >= 0 && (model.node_index as usize) < nodes.len() {
                nodes[model.node_index as usize]
            } else {
                Mat4::IDENTITY
            };

            for mg in &model.mesh_groups {
                for mesh in &mg.meshes {
                    if mesh.indices.is_empty() {
                        continue;
                    }
                    let skinned = !mesh.bones.is_empty()
                        && (mg.vertex_flags & toki_formats::emd::vertex_flags::BLEND_WEIGHT) != 0;
                    let mut verts = Vec::with_capacity(mg.vertices.len());
                    for v in &mg.vertices {
                        let m = if skinned {
                            let mut acc = Mat4::ZERO;
                            let mut wsum = 0.0f32;
                            for k in 0..4 {
                                let w = v.blend_weights[k];
                                if w > 0.0 {
                                    let bi = mesh
                                        .bones
                                        .get(v.blend_indices[k] as usize)
                                        .copied()
                                        .unwrap_or(0)
                                        as usize;
                                    if let Some(&pm) = palette.get(bi) {
                                        acc += pm * w;
                                        wsum += w;
                                    }
                                }
                            }
                            if wsum > 0.0 { acc } else { attach_mat }
                        } else {
                            attach_mat
                        };
                        let p = m.transform_point3(Vec3::from(v.position));
                        let n = m
                            .transform_vector3(Vec3::from(v.normal))
                            .normalize_or(Vec3::Y);
                        let t = m
                            .transform_vector3(Vec3::from(v.tangent))
                            .normalize_or(Vec3::X);
                        verts.push(VfxVertex {
                            position: p.to_array(),
                            normal: n.to_array(),
                            tangent: t.to_array(),
                            uv0: v.uv,
                            uv1: v.uv2,
                            color: [
                                v.color[0] as f32 / 255.0,
                                v.color[1] as f32 / 255.0,
                                v.color[2] as f32 / 255.0,
                                (v.color[3] as f32 / 255.0) * alpha,
                            ],
                        });
                    }
                    let tex_defs = mg
                        .texture_groups
                        .get(mesh.texture_group_index as usize)
                        .cloned()
                        .unwrap_or_default();
                    out.push(ObjectDrawBatch {
                        material_name: mesh.material_name.clone(),
                        tex_defs,
                        vertices: verts,
                        indices: mesh.indices.clone(),
                        anim: self.evaluate_material_anim(&mesh.material_name),
                    });
                }
            }
        }
        out
    }
}

pub struct ObjectDrawBatch {
    pub material_name: String,
    pub tex_defs: Vec<toki_formats::emd::EmdTextureDef>,
    pub vertices: Vec<VfxVertex>,
    pub indices: Vec<u32>,
    pub anim: MaterialAnimOverrides,
}
