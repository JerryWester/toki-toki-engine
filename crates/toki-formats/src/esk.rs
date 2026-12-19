//! `#ESK` skeletons and `.nsk` (ESK + embedded EMD) containers.
//!
//! Layout and transform math match `xgcore/Eva/{Skeleton,SkeletonCore,TransformMath}.cpp`.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use crate::bin_util::*;
use crate::emd::Emd;
use crate::{FormatError, Result};

/// Translation, quaternion rotation `(x, y, z, w)`, and scale of one bone (`XG::Eva::Transform`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneTransform {
    pub position: [f32; 4],
    /// Quaternion `(x, y, z, w)`.
    pub rotation: [f32; 4],
    pub scale: [f32; 4],
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0, 1.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 4],
        }
    }
}

impl BoneTransform {
    #[inline]
    pub fn pos_vec3(&self) -> Vec3 {
        Vec3::new(self.position[0], self.position[1], self.position[2])
    }

    #[inline]
    pub fn rot_quat(&self) -> Quat {
        Quat::from_xyzw(
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
            self.rotation[3],
        )
    }

    #[inline]
    pub fn scale_vec3(&self) -> Vec3 {
        Vec3::new(self.scale[0], self.scale[1], self.scale[2])
    }

    /// Composes `parent * local` identically to `XG::Eva::Transform::operator*=`.
    ///
    /// Note that `XG::Eva` uses row-vector quaternion multiplication (`q * p * conj(q)`
    /// for rotating a point, and `parent.rot * local.rot` for orientation).
    pub fn compose(&self, local: &BoneTransform) -> BoneTransform {
        let p_pos = self.pos_vec3();
        let p_rot = self.rot_quat();
        let p_scl = self.scale_vec3();

        let l_pos = local.pos_vec3();
        let l_rot = local.rot_quat();
        let l_scl = local.scale_vec3();

        let translated = if l_pos != Vec3::ZERO {
            let scaled = l_pos * p_scl;
            let rotated = p_rot * scaled;
            p_pos + rotated
        } else {
            p_pos
        };

        let rotated = if l_rot != Quat::IDENTITY {
            p_rot * l_rot
        } else {
            p_rot
        };

        let scaled = l_scl * p_scl;

        BoneTransform {
            position: [translated.x, translated.y, translated.z, self.position[3]],
            rotation: [rotated.x, rotated.y, rotated.z, rotated.w],
            scale: [scaled.x, scaled.y, scaled.z, local.scale[3] * self.scale[3]],
        }
    }

    pub fn to_mat4(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale_vec3(),
            self.rot_quat().normalize(),
            self.pos_vec3(),
        )
    }
}

/// Per-bone mirror rule (`EanMirror` / `ESK_MIRROR`, 8 bytes per bone at `mirror_offset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EskMirror {
    /// Bitfield packing 5-bit channel rules:
    /// - bits 0..5, 5..10, 10..15: `translate_{x,y,z}` (nonzero => negate)
    /// - bits 16..21, 21..26, 26..31: `rotate_{x,y,z}` (`0=keep, 1=-a, 2=pi-a, 3=-pi-a`)
    pub bits: u32,
    /// Partner bone index (`< 0` means the bone itself).
    pub node_index: i16,
    pub unk06: u16,
}

impl EskMirror {
    #[inline]
    pub fn translate_x(&self) -> u32 {
        self.bits & 0x1F
    }
    #[inline]
    pub fn translate_y(&self) -> u32 {
        (self.bits >> 5) & 0x1F
    }
    #[inline]
    pub fn translate_z(&self) -> u32 {
        (self.bits >> 10) & 0x1F
    }
    #[inline]
    pub fn rotate_x(&self) -> u32 {
        (self.bits >> 16) & 0x1F
    }
    #[inline]
    pub fn rotate_y(&self) -> u32 {
        (self.bits >> 21) & 0x1F
    }
    #[inline]
    pub fn rotate_z(&self) -> u32 {
        (self.bits >> 26) & 0x1F
    }
}

/// `ESK_SOLVER_IK` (kind `0`, 12 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EskIkSolver {
    pub mode: u8,
    pub flags: u8,
    pub nodes: [i16; 5],
}

/// `ESK_SOLVER_MERGE` (kind `1`, 20 bytes) — twist/helper bone blend evaluated by `Skeleton::SolveMerge`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EskMergeSolver {
    pub mode: u8,
    pub flags: u8,
    /// `[target, first, second]` node indices.
    pub nodes: [i16; 3],
    /// `[translate_weight, rotate_weight, scale_weight]`.
    pub weights: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub child: Option<usize>,
    pub sibling: Option<usize>,
    /// Transform relative to the parent bone in bind pose (`m_bind_transforms`).
    pub relative: BoneTransform,
    /// Optional explicit inverse bind matrix stored in the `#ESK` absolute block (`m_offset_matrices`).
    pub inv_bind: Option<Mat4>,
}

#[derive(Debug, Clone, Default)]
pub struct Esk {
    pub bones: Vec<Bone>,
    /// Root motion / base bone index from `ESK_SKELETON::base_node_index` (`+0x02`).
    pub base_node_index: Option<usize>,
    pub ik_solvers: Vec<EskIkSolver>,
    pub merge_solvers: Vec<EskMergeSolver>,
    pub mirrors: Vec<EskMirror>,
    pub crc32: u32,
    pub adler32: u32,
}

impl Esk {
    /// Parses an `#ESK` file (or the `#ESK` head of an `.nsk` file).
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#ESK")?;
        let skel = u32_at(d, 0x10)? as usize;
        Self::parse_skeleton_block(d, skel)
    }

    /// Parses a raw skeleton block starting at `skel` (used by both `#ESK` and `#EAN`).
    pub fn parse_skeleton_block(d: &[u8], skel: usize) -> Result<Self> {
        let count = u16_at(d, skel)? as usize;
        let base_raw = i16_at(d, skel + 0x02)?;
        let base_node_index =
            (base_raw >= 0 && (base_raw as usize) < count).then_some(base_raw as usize);

        let indices = skel + u32_at(d, skel + 0x04)? as usize;
        let names = skel + u32_at(d, skel + 0x08)? as usize;
        let rel = u32_at(d, skel + 0x0C)? as usize;
        let abs = u32_at(d, skel + 0x10)? as usize;
        let solvers_off = u32_at(d, skel + 0x14)? as usize;
        let mirror_off = u32_at(d, skel + 0x18)? as usize;
        let crc32 = u32_at(d, skel + 0x1C).unwrap_or(0);
        let adler32 = u32_at(d, skel + 0x20).unwrap_or(0);

        let opt_idx = |v: i16| (v >= 0 && (v as usize) < count).then_some(v as usize);

        let mut bones = Vec::with_capacity(count);
        for i in 0..count {
            let parent = i16_at(d, indices + i * 8)?;
            let child = i16_at(d, indices + i * 8 + 2)?;
            let sibling = i16_at(d, indices + i * 8 + 4)?;
            let name_rel = u32_at(d, names + i * 4)? as usize;
            let name = if name_rel != 0 {
                cstr_at(d, skel + name_rel)?
            } else {
                String::new()
            };
            let relative = if rel != 0 {
                let t = skel + rel + i * 48;
                BoneTransform {
                    position: f32s_at::<4>(d, t)?,
                    rotation: f32s_at::<4>(d, t + 16)?,
                    scale: f32s_at::<4>(d, t + 32)?,
                }
            } else {
                BoneTransform::default()
            };
            let inv_bind = if abs != 0 {
                let m = f32s_at::<16>(d, skel + abs + i * 64)?;
                // XV2 EmMatrix uses row-vector convention; rows become columns in glam Mat4.
                Some(Mat4::from_cols_array(&m))
            } else {
                None
            };
            bones.push(Bone {
                name,
                parent: opt_idx(parent),
                child: opt_idx(child),
                sibling: opt_idx(sibling),
                relative,
                inv_bind,
            });
        }

        // Parse IK & Merge solver list (`ESK_SOLVER_LIST` at `skel + solvers_off`).
        let mut ik_solvers = Vec::new();
        let mut merge_solvers = Vec::new();
        if solvers_off != 0 && skel + solvers_off + 4 <= d.len() {
            let list_base = skel + solvers_off;
            let solver_count = u8_at(d, list_base)? as usize;
            let mut cursor = list_base + 4;
            for _ in 0..solver_count {
                if cursor + 4 > d.len() {
                    break;
                }
                let kind = u16_at(d, cursor)?;
                let next = u16_at(d, cursor + 2)? as usize;
                let payload = cursor + 4;
                match kind {
                    0 if payload + 12 <= d.len() => {
                        let mode = u8_at(d, payload)?;
                        let flags = u8_at(d, payload + 1)?;
                        let mut nodes = [0i16; 5];
                        for (k, n) in nodes.iter_mut().enumerate() {
                            *n = i16_at(d, payload + 2 + k * 2)?;
                        }
                        ik_solvers.push(EskIkSolver { mode, flags, nodes });
                    }
                    1 if payload + 20 <= d.len() => {
                        let mode = u8_at(d, payload)?;
                        let flags = u8_at(d, payload + 1)?;
                        let nodes = [
                            i16_at(d, payload + 2)?,
                            i16_at(d, payload + 4)?,
                            i16_at(d, payload + 6)?,
                        ];
                        let weights = [
                            f32_at(d, payload + 8)?,
                            f32_at(d, payload + 12)?,
                            f32_at(d, payload + 16)?,
                        ];
                        merge_solvers.push(EskMergeSolver {
                            mode,
                            flags,
                            nodes,
                            weights,
                        });
                    }
                    _ => {}
                }
                if next == 0 {
                    break;
                }
                cursor += next;
            }
        }

        // Parse per-bone mirror rules (`ESK_MIRROR` at `skel + mirror_off`, 8 bytes/bone).
        let mut mirrors = Vec::new();
        if mirror_off != 0 && skel + mirror_off + count * 8 <= d.len() {
            mirrors.reserve(count);
            let mbase = skel + mirror_off;
            for i in 0..count {
                let o = mbase + i * 8;
                mirrors.push(EskMirror {
                    bits: u32_at(d, o)?,
                    node_index: i16_at(d, o + 4)?,
                    unk06: u16_at(d, o + 6)?,
                });
            }
        }

        Ok(Self {
            bones,
            base_node_index,
            ik_solvers,
            merge_solvers,
            mirrors,
            crc32,
            adler32,
        })
    }

    /// Case-insensitive bone lookup matching `SkeletonCore::FindNodeIndex`.
    pub fn find_bone_index(&self, name: &str) -> Option<usize> {
        self.bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(name))
    }

    /// Merges secondary part bones (such as `*_hair_scd.esk` or `*_obi_scd.esk`)
    /// into this skeleton, attaching new bones onto matching existing parent bones.
    pub fn merge(&mut self, other: &Esk) {
        let mut by_name: HashMap<String, usize> = self
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.to_ascii_uppercase(), i))
            .collect();

        // Map each bone index in `other` to its resolved index in `self`.
        let mut mapped = vec![0usize; other.bones.len()];
        for (i, bone) in other.bones.iter().enumerate() {
            let key = bone.name.to_ascii_uppercase();
            if let Some(&existing) = by_name.get(&key) {
                mapped[i] = existing;
            } else {
                let parent = bone.parent.and_then(|p| {
                    if p < i {
                        Some(mapped[p])
                    } else {
                        by_name
                            .get(&other.bones[p].name.to_ascii_uppercase())
                            .copied()
                    }
                });
                let new_idx = self.bones.len();
                self.bones.push(Bone {
                    name: bone.name.clone(),
                    parent,
                    child: None,
                    sibling: None,
                    relative: bone.relative,
                    // Recompute inv_bind from the merged hierarchy so SCD attachments align cleanly.
                    inv_bind: None,
                });
                by_name.insert(key, new_idx);
                mapped[i] = new_idx;
            }
        }
    }

    /// Evaluates global bone transforms from per-bone `local` transforms and runs
    /// `ESK_SOLVER_MERGE` twist solvers (matching `Skeleton::CalcNodeGlobalTransforms` +
    /// `Skeleton::SolveNodeGlobalTransforms`).
    pub fn compute_global_transforms(&self, local: &[BoneTransform]) -> Vec<BoneTransform> {
        let n = self.bones.len();
        let mut global = vec![BoneTransform::default(); n];
        let mut resolved = vec![false; n];

        fn resolve(
            i: usize,
            esk: &Esk,
            local: &[BoneTransform],
            global: &mut [BoneTransform],
            resolved: &mut [bool],
            depth: usize,
        ) {
            if resolved[i] {
                return;
            }
            let g = match esk.bones[i].parent {
                Some(p) if depth < 256 => {
                    resolve(p, esk, local, global, resolved, depth + 1);
                    global[p].compose(&local[i])
                }
                _ => local[i],
            };
            global[i] = g;
            resolved[i] = true;
        }

        for i in 0..n {
            resolve(i, self, local, &mut global, &mut resolved, 0);
        }

        self.solve_merges(local, &mut global);
        global
    }

    /// Runs `ESK_SOLVER_MERGE` twist/helper constraints in place (matches `Skeleton::SolveMerge`).
    fn solve_merges(&self, local: &[BoneTransform], global: &mut [BoneTransform]) {
        let n = self.bones.len();
        for m in &self.merge_solvers {
            let (idx, i1, i2) = (m.nodes[0], m.nodes[1], m.nodes[2]);
            if idx < 0 || i1 < 0 || i2 < 0 {
                continue;
            }
            let (idx, i1, i2) = (idx as usize, i1 as usize, i2 as usize);
            if idx >= n || i1 >= n || i2 >= n {
                continue;
            }
            let parent = self.bones[idx]
                .parent
                .map(|p| global[p])
                .unwrap_or_default();
            let first = global[i1];
            let second = global[i2];

            let mut out = global[idx];
            if (m.flags & 1) != 0 {
                let w = m.weights[0];
                for c in 0..4 {
                    out.position[c] = (second.position[c] - first.position[c]) * w + first.position[c];
                }
            } else {
                let composed = parent.compose(&local[idx]);
                out.position = composed.position;
            }

            if (m.flags & 2) != 0 {
                let w = m.weights[1];
                let mut q = [0.0f32; 4];
                for c in 0..4 {
                    q[c] = (second.rotation[c] - first.rotation[c]) * w + first.rotation[c];
                }
                out.rotation = q;
            } else {
                let r = parent.rot_quat() * local[idx].rot_quat();
                out.rotation = [r.x, r.y, r.z, r.w];
            }

            if (m.flags & 4) != 0 {
                let w = m.weights[2];
                for c in 0..4 {
                    out.scale[c] = (second.scale[c] - first.scale[c]) * w + first.scale[c];
                }
            } else {
                out.scale = parent.scale;
            }

            global[idx] = out;

            // Propagate to descendants of `idx` (`CalcNodeGlobalTransformsPartial`).
            for child_i in 0..n {
                if self.bones[child_i].parent == Some(idx) {
                    self.recompute_subtree(child_i, local, global, 0);
                }
            }
        }
    }

    fn recompute_subtree(
        &self,
        i: usize,
        local: &[BoneTransform],
        global: &mut [BoneTransform],
        depth: usize,
    ) {
        if depth >= 64 {
            return;
        }
        if let Some(p) = self.bones[i].parent {
            global[i] = global[p].compose(&local[i]);
        }
        for c in 0..self.bones.len() {
            if self.bones[c].parent == Some(i) {
                self.recompute_subtree(c, local, global, depth + 1);
            }
        }
    }

    /// Computes bind-pose world matrices for every bone.
    pub fn bind_world_matrices(&self) -> Vec<Mat4> {
        let local: Vec<BoneTransform> = self.bones.iter().map(|b| b.relative).collect();
        self.compute_global_transforms(&local)
            .iter()
            .map(BoneTransform::to_mat4)
            .collect()
    }

    /// Computes inverse bind matrices for every bone (preferring explicit `#ESK`
    /// inverse bind matrices when present, falling back to `bind_world.inverse()`).
    pub fn inverse_bind_matrices(&self) -> Vec<Mat4> {
        let bind_world = self.bind_world_matrices();
        self.bones
            .iter()
            .enumerate()
            .map(|(i, b)| b.inv_bind.unwrap_or_else(|| bind_world[i].inverse()))
            .collect()
    }
}

/// A `.nsk` model: skeleton header followed by an embedded `#EMD`.
#[derive(Debug, Clone)]
pub struct Nsk {
    pub skeleton: Esk,
    pub emd: Emd,
}

impl Nsk {
    pub fn parse(d: &[u8]) -> Result<Self> {
        let skeleton = Esk::parse(d)?;
        let hinted = u32_at(d, 0x14)? as usize;
        let emd_offset = if d.get(hinted..hinted + 4) == Some(b"#EMD") {
            hinted
        } else {
            d.windows(4)
                .position(|w| w == b"#EMD")
                .ok_or(FormatError::Unsupported("NSK has no embedded #EMD"))?
        };
        let emd = Emd::parse(&d[emd_offset..])?;
        Ok(Self { skeleton, emd })
    }
}
