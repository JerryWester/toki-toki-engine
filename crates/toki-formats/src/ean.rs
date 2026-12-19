//! `#EAN` skeletal animation parser and pose evaluator.
//!
//! Each `#EAN` file embeds an `#ESK` skeleton followed by a table of named
//! animation clips. Each clip contains per-bone keyframe tracks for Position
//! (`0`), Orientation quaternion (`1`), and Scale (`2`).

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use crate::bin_util::*;
use crate::esk::Esk;
use crate::{FormatError, Result};

/// A single keyframed vector track (`frame -> [x, y, z, w]`).
#[derive(Debug, Clone, Default)]
pub struct KeyframeTrack {
    pub frames: Vec<u16>,
    pub values: Vec<[f32; 4]>,
}

impl KeyframeTrack {
    pub fn sample_vec3(&self, frame: f32) -> Option<Vec3> {
        if self.frames.is_empty() {
            return None;
        }
        let (i0, i1, t) = self.bracket(frame);
        let a = Vec3::new(self.values[i0][0], self.values[i0][1], self.values[i0][2]);
        let b = Vec3::new(self.values[i1][0], self.values[i1][1], self.values[i1][2]);
        Some(a.lerp(b, t))
    }

    pub fn sample_quat(&self, frame: f32) -> Option<Quat> {
        if self.frames.is_empty() {
            return None;
        }
        let (i0, i1, t) = self.bracket(frame);
        let mut a = Quat::from_xyzw(
            self.values[i0][0],
            self.values[i0][1],
            self.values[i0][2],
            self.values[i0][3],
        )
        .normalize();
        let b = Quat::from_xyzw(
            self.values[i1][0],
            self.values[i1][1],
            self.values[i1][2],
            self.values[i1][3],
        )
        .normalize();
        if a.dot(b) < 0.0 {
            a = -a;
        }
        Some(a.slerp(b, t))
    }

    fn bracket(&self, frame: f32) -> (usize, usize, f32) {
        let last = self.frames.len() - 1;
        if last == 0 || frame <= self.frames[0] as f32 {
            return (0, 0, 0.0);
        }
        if frame >= self.frames[last] as f32 {
            return (last, last, 0.0);
        }
        // Binary search for the first keyframe > frame.
        let mut lo = 0usize;
        let mut hi = last;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if (self.frames[mid] as f32) <= frame {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let f0 = self.frames[lo] as f32;
        let f1 = self.frames[hi] as f32;
        let t = if f1 > f0 { (frame - f0) / (f1 - f0) } else { 0.0 };
        (lo, hi, t.clamp(0.0, 1.0))
    }
}

/// Animated channels for one bone inside an [`EanClip`].
#[derive(Debug, Clone, Default)]
pub struct EanNode {
    pub bone_name: String,
    pub position: Option<KeyframeTrack>,
    pub rotation: Option<KeyframeTrack>,
    pub scale: Option<KeyframeTrack>,
}

/// One decoded animation clip from an `#EAN` archive.
#[derive(Debug, Clone)]
pub struct EanClip {
    pub name: String,
    pub frame_count: u32,
    pub nodes: Vec<EanNode>,
    by_bone: HashMap<String, usize>,
}

impl EanClip {
    /// Parses a single animation clip by index from an `#EAN` file buffer.
    pub fn parse_index(d: &[u8], index: usize) -> Result<Self> {
        expect_magic(d, b"#EAN")?;
        let anim_count = u16_at(d, 0x12)? as usize;
        if index >= anim_count {
            return Err(FormatError::Unsupported("EAN animation index out of range"));
        }
        let skel_off = u32_at(d, 0x14)? as usize;
        let anim_tbl = u32_at(d, 0x18)? as usize;
        let name_tbl = u32_at(d, 0x1C)? as usize;

        let ean_skel = Esk::parse_skeleton_block(d, skel_off)?;
        let aoff = u32_at(d, anim_tbl + index * 4)? as usize;
        if aoff == 0 {
            return Err(FormatError::Unsupported("EAN animation entry is empty"));
        }
        let name_off = u32_at(d, name_tbl + index * 4)? as usize;
        let name = if name_off != 0 {
            cstr_at(d, name_off)?
        } else {
            format!("anim_{index}")
        };

        let index_size = u8_at(d, aoff + 2)?; // 0 => u8, 1 => u16
        let float_size = u8_at(d, aoff + 3)?; // 1 => f16, 2 => f32
        let frame_count = u32_at(d, aoff + 4)?;
        let node_count = u32_at(d, aoff + 8)? as usize;
        let node_tbl = aoff + u32_at(d, aoff + 0x0C)? as usize;

        let mut nodes = Vec::with_capacity(node_count);
        for n in 0..node_count {
            let noff = aoff + u32_at(d, node_tbl + n * 4)? as usize;
            let bone_idx = u16_at(d, noff)? as usize;
            let kf_count = u16_at(d, noff + 2)? as usize;
            let kf_tbl = noff + u32_at(d, noff + 4)? as usize;

            let bone_name = ean_skel
                .bones
                .get(bone_idx)
                .map(|b| b.name.clone())
                .unwrap_or_default();

            let mut node = EanNode {
                bone_name,
                ..Default::default()
            };

            for k in 0..kf_count {
                let koff = noff + u32_at(d, kf_tbl + k * 4)? as usize;
                let comp = u8_at(d, koff)?;
                let count = u32_at(d, koff + 4)? as usize;
                let idx_base = koff + u32_at(d, koff + 8)? as usize;
                let val_base = koff + u32_at(d, koff + 12)? as usize;

                let mut frames = Vec::with_capacity(count);
                for i in 0..count {
                    let f = if index_size == 0 {
                        u8_at(d, idx_base + i)? as u16
                    } else {
                        u16_at(d, idx_base + i * 2)?
                    };
                    frames.push(f);
                }

                let mut values = Vec::with_capacity(count);
                for i in 0..count {
                    let v = if float_size == 1 {
                        let o = val_base + i * 8;
                        [
                            half_at(d, o)?,
                            half_at(d, o + 2)?,
                            half_at(d, o + 4)?,
                            half_at(d, o + 6)?,
                        ]
                    } else {
                        f32s_at::<4>(d, val_base + i * 16)?
                    };
                    values.push(v);
                }

                let track = KeyframeTrack { frames, values };
                match comp {
                    0 => node.position = Some(track),
                    1 => node.rotation = Some(track),
                    2 => node.scale = Some(track),
                    _ => {}
                }
            }

            nodes.push(node);
        }

        let by_bone = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.bone_name.clone(), i))
            .collect();

        Ok(Self {
            name,
            frame_count,
            nodes,
            by_bone,
        })
    }

    pub fn node(&self, bone_name: &str) -> Option<&EanNode> {
        self.by_bone.get(bone_name).map(|&i| &self.nodes[i])
    }
}

/// Evaluates world-space pose matrices and skinning palette (`pose_world * inv_bind`)
/// for `esk` at `frame` (looping over `clip.frame_count`).
pub fn evaluate_skin_matrices(
    esk: &Esk,
    inv_bind: &[Mat4],
    clip: Option<&EanClip>,
    frame: f32,
) -> Vec<Mat4> {
    let wrapped_frame = clip
        .filter(|c| c.frame_count > 1)
        .map(|c| frame.rem_euclid((c.frame_count - 1) as f32))
        .unwrap_or(0.0);

    let mut local = Vec::with_capacity(esk.bones.len());
    for bone in &esk.bones {
        let base_pos = Vec3::new(
            bone.relative.position[0],
            bone.relative.position[1],
            bone.relative.position[2],
        );
        let base_rot = Quat::from_xyzw(
            bone.relative.rotation[0],
            bone.relative.rotation[1],
            bone.relative.rotation[2],
            bone.relative.rotation[3],
        )
        .normalize();
        let base_scale = Vec3::new(
            bone.relative.scale[0],
            bone.relative.scale[1],
            bone.relative.scale[2],
        );

        let (pos, rot, scale) = if let Some(node) = clip.and_then(|c| c.node(&bone.name)) {
            let p = node
                .position
                .as_ref()
                .and_then(|t| t.sample_vec3(wrapped_frame))
                .map(|dp| base_pos + dp)
                .unwrap_or(base_pos);
            let r = node
                .rotation
                .as_ref()
                .and_then(|t| t.sample_quat(wrapped_frame))
                .map(|dr| (base_rot * dr).normalize())
                .unwrap_or(base_rot);
            let s = node
                .scale
                .as_ref()
                .and_then(|t| t.sample_vec3(wrapped_frame))
                .map(|ds| base_scale * ds)
                .unwrap_or(base_scale);
            (p, r, s)
        } else {
            (base_pos, base_rot, base_scale)
        };

        local.push(Mat4::from_scale_rotation_translation(scale, rot, pos));
    }

    let mut world: Vec<Option<Mat4>> = vec![None; esk.bones.len()];
    fn resolve(i: usize, esk: &Esk, local: &[Mat4], world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
        if let Some(m) = world[i] {
            return m;
        }
        let m = match esk.bones[i].parent {
            Some(p) if depth < 256 => resolve(p, esk, local, world, depth + 1) * local[i],
            _ => local[i],
        };
        world[i] = Some(m);
        m
    }

    (0..esk.bones.len())
        .map(|i| {
            let w = resolve(i, esk, &local, &mut world, 0);
            let ib = inv_bind.get(i).copied().unwrap_or(Mat4::IDENTITY);
            w * ib
        })
        .collect()
}
