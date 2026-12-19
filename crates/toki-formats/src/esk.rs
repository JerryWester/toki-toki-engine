//! `#ESK` skeletons and `.nsk` (ESK + embedded EMD) containers.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use crate::bin_util::*;
use crate::emd::Emd;
use crate::{FormatError, Result};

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
    pub fn to_mat4(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::new(self.scale[0], self.scale[1], self.scale[2]),
            Quat::from_xyzw(
                self.rotation[0],
                self.rotation[1],
                self.rotation[2],
                self.rotation[3],
            )
            .normalize(),
            Vec3::new(self.position[0], self.position[1], self.position[2]),
        )
    }
}

#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// Transform relative to the parent bone in bind pose.
    pub relative: BoneTransform,
    /// Optional explicit inverse bind matrix stored in the `#ESK` absolute block.
    pub inv_bind: Option<Mat4>,
}

#[derive(Debug, Clone, Default)]
pub struct Esk {
    pub bones: Vec<Bone>,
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
        let indices = skel + u32_at(d, skel + 0x04)? as usize;
        let names = skel + u32_at(d, skel + 0x08)? as usize;
        let rel = u32_at(d, skel + 0x0C)? as usize;
        let abs = u32_at(d, skel + 0x10)? as usize;

        let mut bones = Vec::with_capacity(count);
        for i in 0..count {
            let parent = i16_at(d, indices + i * 8)?;
            let name = cstr_at(d, skel + u32_at(d, names + i * 4)? as usize)?;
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
                parent: (parent >= 0 && (parent as usize) < count).then_some(parent as usize),
                relative,
                inv_bind,
            });
        }
        Ok(Self { bones })
    }

    /// Merges secondary part bones (such as `*_hair_scd.esk` or `*_obi_scd.esk`)
    /// into this skeleton, attaching new bones onto matching existing parent bones.
    pub fn merge(&mut self, other: &Esk) {
        let mut by_name: HashMap<String, usize> = self
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.clone(), i))
            .collect();

        // Map each bone index in `other` to its resolved index in `self`.
        let mut mapped = vec![0usize; other.bones.len()];
        for (i, bone) in other.bones.iter().enumerate() {
            if let Some(&existing) = by_name.get(&bone.name) {
                mapped[i] = existing;
            } else {
                let parent = bone.parent.and_then(|p| {
                    if p < i {
                        Some(mapped[p])
                    } else {
                        by_name.get(&other.bones[p].name).copied()
                    }
                });
                let new_idx = self.bones.len();
                self.bones.push(Bone {
                    name: bone.name.clone(),
                    parent,
                    relative: bone.relative,
                    // Recompute inv_bind from the merged hierarchy so SCD attachments align cleanly.
                    inv_bind: None,
                });
                by_name.insert(bone.name.clone(), new_idx);
                mapped[i] = new_idx;
            }
        }
    }

    /// Computes bind-pose world matrices for every bone.
    pub fn bind_world_matrices(&self) -> Vec<Mat4> {
        let mut world: Vec<Option<Mat4>> = vec![None; self.bones.len()];
        fn resolve(i: usize, esk: &Esk, world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
            if let Some(m) = world[i] {
                return m;
            }
            let local = esk.bones[i].relative.to_mat4();
            let m = match esk.bones[i].parent {
                Some(p) if depth < 256 => resolve(p, esk, world, depth + 1) * local,
                _ => local,
            };
            world[i] = Some(m);
            m
        }
        (0..self.bones.len())
            .map(|i| resolve(i, self, &mut world, 0))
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
