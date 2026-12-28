//! `#EMO` + `#EMA` VFX object runtime (`xgcore/Eva/EmObject.cpp`, `EmMotion.cpp`,
//! `DBXV2/Game/Vfx/Object.cpp`).
//!
//! Evaluates `.obj.ema` node TRS animations and `.mat.ema` material color/UV
//! animations (such as `AuraLoop_B.emo` + `AuraLoop_B.obj.ema` + `.mat.ema`),
//! outputting `VfxVertex` geometry and per-material `MaterialAnimOverrides`.

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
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

/// A motion of an object with the frame it was last set to.
#[derive(Debug, Clone, Copy)]
struct PlayingMotion {
    id: usize,
    frame_count: f32,
    frame: f32,
}

/// One live `#EMO` VFX instance (`XG::Game::Vfx::Object`).
pub struct ObjectInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    pub resource_index: usize,
    pub transform: EffectTransform,
    pub resource: Arc<EmoResource>,
    /// Of the nodes and of the materials.
    motions: [Option<PlayingMotion>; 2],
    frame: f32,
    /// One frame after the longest motion; 0 without motions.
    max_frame: f32,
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
        // `Object::SetMotion`: an id that a file does not have plays its motion 0.
        let motions = [&resource.obj_motion, &resource.mat_motion].map(|file| {
            let file = file.as_ref()?;
            let id = transform.entry.motion_id as usize;
            let id = if file.motion(id).is_some() { id } else { 0 };
            let frame_count = f32::from(file.motion(id)?.frame_count);
            Some(PlayingMotion {
                id,
                frame_count,
                frame: 0.0,
            })
        });
        let mut max_frame = 0.0;
        for motion in motions.iter().flatten() {
            if max_frame < motion.frame_count {
                max_frame = motion.frame_count + 1.0;
            }
        }
        Self {
            effect_id,
            package_key,
            resource_index,
            transform,
            resource,
            motions,
            frame: 0.0,
            max_frame,
            finished: false,
        }
    }

    /// One of [`flags24`].
    pub fn has_flag(&self, flag: u32) -> bool {
        self.transform.flags_24 & flag != 0
    }

    /// `Object::Update`. An object without motions stays until it is released.
    pub fn update(&mut self, step: f32) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        if step <= 0.0 || self.max_frame <= 0.0 {
            return;
        }
        self.frame += step;
        for motion in self.motions.iter_mut().flatten() {
            if (self.transform.flags_24 & flags24::LOOP) != 0 {
                let start = f32::from(self.transform.entry.loop_start);
                let mut end = f32::from(self.transform.entry.loop_end);
                if start == end {
                    end = motion.frame_count - 1.0;
                }
                let range = end - start;
                // The game subtracts the range until the frame is before the end, which never
                // happens with a negative one.
                while range > 0.0 && self.frame >= end {
                    self.frame -= range;
                }
            } else if self.frame >= motion.frame_count + 1.0 {
                continue; // keeps its last pose while the other motion plays on
            }
            motion.frame = self.frame;
        }
        if self.frame >= self.max_frame {
            self.finished = true;
        }
    }

    /// The elapsed time that the shaders get (`Object::vf02`).
    pub fn elapsed_normalized(&self) -> f32 {
        self.motions
            .iter()
            .flatten()
            .map(|m| m.frame_count - 1.0)
            .find(|&length| length > 0.0)
            .map_or(0.0, |length| self.frame / length)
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
            && let Some(playing) = self.motions[0]
            && let Some(mot) = ema.motion(playing.id)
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
                let Some(val) = track.evaluate(playing.frame) else {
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
        let Some(playing) = self.motions[1] else {
            return ov;
        };
        let Some(mot) = ema.motion(playing.id) else {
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
            let Some(val) = track.evaluate(playing.frame) else {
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

    /// `VfxObjectMaterialColorMCbFunctor`: white with the alpha of the distance. The callback is
    /// only there with the flag; what the game has in the register without it is not known, so
    /// such objects are taken as opaque.
    pub fn color(&self) -> Vec4 {
        let fades = (self.transform.flags_24 & flags24::FADE_NEAR_FAR) != 0;
        Vec3::ONE.extend(if fades { self.transform.alpha } else { 1.0 })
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
                    let mut verts = Vec::with_capacity(mesh.vertices.len());
                    for v in mesh.vertices.iter().map(|&v| &mg.vertices[v as usize]) {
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
                                v.color[3] as f32 / 255.0,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfx::effect::{VfxCamera, VfxRng};
    use toki_formats::eepk::SpawnEntry;
    use toki_formats::ema::EmaMotion;

    fn object(lengths: [Option<u16>; 2], flags24: u32, looped: [i16; 2]) -> ObjectInstance {
        let [obj_motion, mat_motion] = lengths.map(|length| {
            length.map(|frame_count| {
                Arc::new(EmaFile {
                    motions: vec![Some(EmaMotion {
                        frame_count,
                        ..Default::default()
                    })],
                    ..Default::default()
                })
            })
        });
        let entry = SpawnEntry {
            flags24,
            loop_start: looped[0],
            loop_end: looped[1],
            ..SpawnEntry::default()
        };
        let camera = VfxCamera::from_view_proj(Mat4::IDENTITY, Mat4::IDENTITY, Vec3::ZERO);
        let transform = EffectTransform::new(
            entry,
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &camera,
            &mut VfxRng(1),
        );
        ObjectInstance::new(
            0,
            (0, 0),
            0,
            transform,
            Arc::new(EmoResource {
                emo: Arc::new(EmoFile::default()),
                obj_motion,
                mat_motion,
                material_names: Vec::new(),
                emm: None,
            }),
        )
    }

    fn updates_until_the_end(mut o: ObjectInstance) -> usize {
        (1..1000)
            .find(|_| {
                o.update(1.0);
                o.finished
            })
            .unwrap_or(1000)
    }

    #[test]
    fn ends_a_frame_after_the_longest_motion() {
        assert_eq!(
            updates_until_the_end(object([Some(10), None], 0, [0; 2])),
            11
        );
        assert_eq!(
            updates_until_the_end(object([Some(4), Some(10)], 0, [0; 2])),
            11
        );
        assert_eq!(updates_until_the_end(object([None, None], 0, [0; 2])), 1000);
    }

    #[test]
    fn short_motion_keeps_its_last_pose() {
        let mut o = object([Some(4), Some(10)], 0, [0; 2]);
        for _ in 0..8 {
            o.update(1.0);
        }
        let frames = o.motions.map(|m| m.unwrap().frame);
        assert_eq!(frames, [4.0, 8.0]);
    }

    #[test]
    fn loops_over_its_part_until_stopped() {
        let mut o = object([Some(10), None], flags24::LOOP, [2, 5]);
        let frames: Vec<f32> = (0..7)
            .map(|_| {
                o.update(1.0);
                o.frame
            })
            .collect();
        assert_eq!(frames, [1.0, 2.0, 3.0, 4.0, 2.0, 3.0, 4.0]);
        o.transform.stop();
        assert_eq!(updates_until_the_end(o), 7);
    }
}
