//! `#EAN` skeletal/value animation archive parser, `AnimationSequencer`, pose
//! blending (`Lerp` / `Overwrite` / `Add`), and `EmMotion` curve evaluators.
//!
//! Binary layout, track sampling, mirroring, blending, and skeleton application
//! mirror `xgcore/Eva/{Animation,SkeletonMotioner,TransformMath,EmMotion}.cpp`.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use glam::{Mat4, Quat, Vec3, Vec4};

use crate::bin_util::*;
use crate::esk::{BoneTransform, Esk, EskMirror};
use crate::{FormatError, Result};

/// Node channel presence bits matching `XG::Eva::Animation::m_node_flags`.
pub const FLAG_TRANSLATE: u32 = 1 << 0;
pub const FLAG_ROTATE: u32 = 1 << 1;
pub const FLAG_SCALE: u32 = 1 << 2;
pub const FLAG_EULER: u32 = 1 << 4;

/// `EAN_TRACK::component` identifiers (`Animation.cpp::EanComponent`).
pub const COMP_TRANSLATE: u8 = 0;
pub const COMP_ROTATE: u8 = 1;
pub const COMP_SCALE: u8 = 2;
pub const COMP_EULER: u8 = 4;

/// A single keyframed 4-component track (`frame -> [x, y, z, w]`).
#[derive(Debug, Clone, Default)]
pub struct KeyframeTrack {
    pub frames: Vec<u32>,
    pub values: Vec<[f32; 4]>,
}

impl KeyframeTrack {
    /// Returns `(key_index, next_index, t)` using the exact bracketing semantics
    /// of `findEanKey` in `xgcore/Eva/Animation.cpp`.
    pub fn bracket(&self, frame: f32) -> Option<(usize, usize, f32)> {
        let count = self.frames.len();
        if count == 0 {
            return None;
        }
        let last = count - 1;
        if last == 0 || frame <= self.frames[0] as f32 {
            return Some((0, 0, 0.0));
        }
        if frame >= self.frames[last] as f32 {
            return Some((last, last, 0.0));
        }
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
        if (frame - f0).abs() < f32::EPSILON || f1 <= f0 {
            Some((lo, lo, 0.0))
        } else {
            Some((lo, hi, ((frame - f0) / (f1 - f0)).clamp(0.0, 1.0)))
        }
    }

    pub fn first_value(&self) -> Option<[f32; 4]> {
        self.values.first().copied()
    }

    pub fn last_value(&self) -> Option<[f32; 4]> {
        self.values.last().copied()
    }

    pub fn sample_vec4(&self, frame: f32) -> Option<[f32; 4]> {
        let (i0, i1, t) = self.bracket(frame)?;
        let a = self.values[i0];
        if i0 == i1 || t == 0.0 {
            return Some(a);
        }
        let b = self.values[i1];
        Some([
            (b[0] - a[0]) * t + a[0],
            (b[1] - a[1]) * t + a[1],
            (b[2] - a[2]) * t + a[2],
            (b[3] - a[3]) * t + a[3],
        ])
    }

    pub fn sample_vec3(&self, frame: f32) -> Option<Vec3> {
        let v = self.sample_vec4(frame)?;
        Some(Vec3::new(v[0], v[1], v[2]))
    }

    pub fn sample_quat(&self, frame: f32) -> Option<[f32; 4]> {
        let (i0, i1, t) = self.bracket(frame)?;
        let a = self.values[i0];
        if i0 == i1 || t == 0.0 {
            return Some(a);
        }
        let b = self.values[i1];
        Some(quat_slerp(a, b, t))
    }

    /// Samples an Euler-angle track (`COMP_EULER`) as a quaternion, matching
    /// `sampleEanPose` (`QuatFromEuler` on each key, then linear quaternion blend).
    pub fn sample_euler_quat(&self, frame: f32, mirror: Option<EskMirror>) -> Option<[f32; 4]> {
        let (i0, i1, t) = self.bracket(frame)?;
        let mut a0 = self.values[i0];
        if let Some(m) = mirror {
            mirror_euler_angles(&mut a0, m);
        }
        let q0 = quat_from_euler(a0[0], a0[1], a0[2]);
        if i0 == i1 || t == 0.0 {
            return Some(q0);
        }
        let mut a1 = self.values[i1];
        if let Some(m) = mirror {
            mirror_euler_angles(&mut a1, m);
        }
        let q1 = quat_from_euler(a1[0], a1[1], a1[2]);
        Some([
            (q1[0] - q0[0]) * t + q0[0],
            (q1[1] - q0[1]) * t + q0[1],
            (q1[2] - q0[2]) * t + q0[2],
            (q1[3] - q0[3]) * t + q0[3],
        ])
    }
}

/// Animated channels for one bone/node inside an [`EanClip`].
#[derive(Debug, Clone, Default)]
pub struct EanNode {
    /// Index into the `#EAN` embedded skeleton (`EAN_NODE::index`).
    pub bone_index: usize,
    pub bone_name: String,
    pub position: Option<KeyframeTrack>,
    pub rotation: Option<KeyframeTrack>,
    pub scale: Option<KeyframeTrack>,
    pub euler: Option<KeyframeTrack>,
    /// Raw component tracks preserved for non-skeletal (`anim_type != 0`) animations such as `.cam.ean`.
    pub value_tracks: Vec<(u8, KeyframeTrack)>,
}

/// One decoded animation clip from an `#EAN` archive (`EAN_ANIMATION`).
#[derive(Debug, Clone)]
pub struct EanClip {
    pub index: usize,
    pub name: String,
    pub param: u16,
    pub frame_count: u32,
    /// Shared, because the simulation keeps the same tracks as the renderer.
    pub nodes: Vec<Arc<EanNode>>,
    by_bone_upper: HashMap<String, usize>,
    by_bone_index: HashMap<usize, usize>,
}

impl EanClip {
    /// Parses a single animation clip by index from an `#EAN` file buffer.
    pub fn parse_index(d: &[u8], index: usize) -> Result<Self> {
        expect_magic(d, b"#EAN")?;
        let anim_type = u8_at(d, 0x10)?;
        let anim_count = u16_at(d, 0x12)? as usize;
        if index >= anim_count {
            return Err(FormatError::Unsupported("EAN animation index out of range"));
        }
        let skel_off = u32_at(d, 0x14)? as usize;
        let anim_tbl = u32_at(d, 0x18)? as usize;
        let name_tbl = u32_at(d, 0x1C)? as usize;

        let ean_skel = Esk::parse_skeleton_block(d, skel_off)?;
        parse_clip_at(d, anim_type, &ean_skel, anim_tbl, name_tbl, index)?
            .ok_or(FormatError::Unsupported("EAN animation entry is empty"))
    }

    pub fn node(&self, bone_name: &str) -> Option<&EanNode> {
        self.by_bone_upper
            .get(&bone_name.to_ascii_uppercase())
            .map(|&i| &*self.nodes[i])
    }

    /// [`Self::node`] to keep, without a copy of its tracks.
    pub fn shared_node(&self, bone_name: &str) -> Option<Arc<EanNode>> {
        let index = self.by_bone_upper.get(&bone_name.to_ascii_uppercase())?;
        Some(self.nodes[*index].clone())
    }

    pub fn node_by_index(&self, bone_index: usize) -> Option<&EanNode> {
        self.by_bone_index
            .get(&bone_index)
            .map(|&i| &*self.nodes[i])
    }

    /// Last valid frame index (`frame_count.saturating_sub(1)`).
    pub fn end_frame(&self) -> f32 {
        self.frame_count.saturating_sub(1) as f32
    }
}

/// Animation banks that several characters use, so that a battle has each only
/// once however many fight in it.
#[derive(Debug, Default)]
pub struct SharedEans(Mutex<HashMap<String, SharedEan>>);

/// Empty until the first character that needs it has parsed it.
type SharedEan = Arc<OnceLock<std::result::Result<Arc<Ean>, String>>>;

impl SharedEans {
    /// The bank of a file, which is parsed the first time it is asked for. The
    /// error is for people.
    pub fn parse(&self, path: &str, bytes: &[u8]) -> std::result::Result<Arc<Ean>, String> {
        let mut banks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let bank = banks.entry(path.to_owned()).or_default().clone();
        // Others can be parsed meanwhile.
        drop(banks);
        let parse = || Ean::parse(bytes).map(Arc::new).map_err(|e| e.to_string());
        bank.get_or_init(parse).clone()
    }
}

/// Full `#EAN` animation bank (`EAN_HEADER` + embedded `#ESK` + all indexed clips).
#[derive(Debug, Clone)]
pub struct Ean {
    /// `0` = skeletal `Transform` animation; non-zero = generic value tracks (e.g. `.cam.ean`).
    pub anim_type: u8,
    pub component_count: u8,
    pub skeleton: Esk,
    /// Indexed clips preserving original `#EAN` slot indices (`None` for empty/null table slots).
    pub clips: Vec<Option<EanClip>>,
    by_name_upper: HashMap<String, usize>,
}

impl Ean {
    /// Parses every animation clip in an `#EAN` file buffer.
    pub fn parse(d: &[u8]) -> Result<Self> {
        Self::parse_some(d, |_| true)
    }

    /// Parses only the clips that `is_wanted` picks. The places of the others
    /// are empty.
    pub fn parse_some(d: &[u8], is_wanted: impl Fn(usize) -> bool) -> Result<Self> {
        expect_magic(d, b"#EAN")?;
        let anim_type = u8_at(d, 0x10)?;
        let component_count = u8_at(d, 0x11)?;
        let anim_count = u16_at(d, 0x12)? as usize;
        let skel_off = u32_at(d, 0x14)? as usize;
        let anim_tbl = u32_at(d, 0x18)? as usize;
        let name_tbl = u32_at(d, 0x1C)? as usize;

        let skeleton = if skel_off != 0 {
            Esk::parse_skeleton_block(d, skel_off)?
        } else {
            Esk::default()
        };

        let mut clips = Vec::with_capacity(anim_count);
        let mut by_name_upper = HashMap::with_capacity(anim_count);
        for i in 0..anim_count {
            let clip = match is_wanted(i) {
                true => parse_clip_at(d, anim_type, &skeleton, anim_tbl, name_tbl, i)?,
                false => None,
            };
            if let Some(ref c) = clip {
                by_name_upper
                    .entry(c.name.to_ascii_uppercase())
                    .or_insert(i);
            }
            clips.push(clip);
        }

        Ok(Self {
            anim_type,
            component_count,
            skeleton,
            clips,
            by_name_upper,
        })
    }

    pub fn clip(&self, id: usize) -> Option<&EanClip> {
        self.clips.get(id).and_then(|c| c.as_ref())
    }

    pub fn find_clip(&self, name: &str) -> Option<(usize, &EanClip)> {
        let &id = self.by_name_upper.get(&name.to_ascii_uppercase())?;
        self.clip(id).map(|c| (id, c))
    }

    pub fn non_empty_count(&self) -> usize {
        self.clips.iter().filter(|c| c.is_some()).count()
    }
}

fn parse_clip_at(
    d: &[u8],
    anim_type: u8,
    ean_skel: &Esk,
    anim_tbl: usize,
    name_tbl: usize,
    index: usize,
) -> Result<Option<EanClip>> {
    let aoff = u32_at(d, anim_tbl + index * 4)? as usize;
    if aoff == 0 {
        return Ok(None);
    }
    let name_off = if name_tbl != 0 {
        u32_at(d, name_tbl + index * 4)? as usize
    } else {
        0
    };
    let name = if name_off != 0 {
        cstr_at(d, name_off)?
    } else {
        format!("anim_{index}")
    };

    let param = u16_at(d, aoff)?;
    let frame_format = u8_at(d, aoff + 2)?; // 0 => u8, 1 => u16, 2 => u32
    let value_format = u8_at(d, aoff + 3)?; // 0 => u8, 1 => f16, 2 => f32
    let frame_count = u32_at(d, aoff + 4)?;
    let node_count = u32_at(d, aoff + 8)? as usize;
    let node_tbl = aoff + u32_at(d, aoff + 0x0C)? as usize;

    let mut nodes = Vec::with_capacity(node_count);
    for n in 0..node_count {
        let node_rel = u32_at(d, node_tbl + n * 4)? as usize;
        if node_rel == 0 {
            continue;
        }
        let noff = aoff + node_rel;
        let bone_idx = u16_at(d, noff)? as usize;
        let kf_count = u16_at(d, noff + 2)? as usize;
        let kf_tbl = noff + u32_at(d, noff + 4)? as usize;

        let bone_name = ean_skel
            .bones
            .get(bone_idx)
            .map(|b| b.name.clone())
            .unwrap_or_default();

        let mut node = EanNode {
            bone_index: bone_idx,
            bone_name,
            ..Default::default()
        };

        for k in 0..kf_count {
            let track_rel = u32_at(d, kf_tbl + k * 4)? as usize;
            if track_rel == 0 {
                continue;
            }
            let koff = noff + track_rel;
            let comp = u8_at(d, koff)?;
            let count = u32_at(d, koff + 4)? as usize;
            let idx_base = koff + u32_at(d, koff + 8)? as usize;
            let val_base = koff + u32_at(d, koff + 12)? as usize;

            let mut frames = Vec::with_capacity(count);
            for i in 0..count {
                let f = match frame_format {
                    0 => u8_at(d, idx_base + i)? as u32,
                    1 => u16_at(d, idx_base + i * 2)? as u32,
                    2 => u32_at(d, idx_base + i * 4)?,
                    _ => return Err(FormatError::Unsupported("unknown EAN frame_format")),
                };
                frames.push(f);
            }

            let mut values = Vec::with_capacity(count);
            for i in 0..count {
                let v = match value_format {
                    0 => {
                        let o = val_base + i * 4;
                        [
                            u8_at(d, o)? as f32,
                            u8_at(d, o + 1)? as f32,
                            u8_at(d, o + 2)? as f32,
                            u8_at(d, o + 3)? as f32,
                        ]
                    }
                    1 => {
                        let o = val_base + i * 8;
                        [
                            half_at(d, o)?,
                            half_at(d, o + 2)?,
                            half_at(d, o + 4)?,
                            half_at(d, o + 6)?,
                        ]
                    }
                    2 => f32s_at::<4>(d, val_base + i * 16)?,
                    _ => return Err(FormatError::Unsupported("unknown EAN value_format")),
                };
                values.push(v);
            }

            let track = KeyframeTrack { frames, values };
            if anim_type != 0 {
                node.value_tracks.push((comp, track));
            } else {
                match comp {
                    COMP_TRANSLATE => node.position = Some(track),
                    COMP_ROTATE => node.rotation = Some(track),
                    COMP_SCALE => node.scale = Some(track),
                    COMP_EULER => node.euler = Some(track),
                    _ => node.value_tracks.push((comp, track)),
                }
            }
        }

        nodes.push(Arc::new(node));
    }

    let by_bone_upper = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.bone_name.to_ascii_uppercase(), i))
        .collect();
    let by_bone_index = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.bone_index, i))
        .collect();

    Ok(Some(EanClip {
        index,
        name,
        param,
        frame_count,
        nodes,
        by_bone_upper,
        by_bone_index,
    }))
}

// ============================================================================
// Exact XG::Eva quaternion, Euler, and mirroring math (`TransformMath.cpp`)
// ============================================================================

/// Spherical linear interpolation along the shorter arc (`QuatSlerp` in `TransformMath.cpp`).
/// The trig goes through `libm`, not `std`: the sim needs the same bits on every platform.
pub fn quat_slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    if a == b {
        return a;
    }
    let mut cosine = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let sign = if cosine < 0.0 {
        cosine = -cosine;
        -1.0
    } else {
        1.0
    };
    let (wa, wb) = if cosine < 1.0 - f32::EPSILON {
        let angle = libm::acosf(cosine.clamp(-1.0, 1.0));
        let sin_a = (1.0 - cosine * cosine).max(0.0).sqrt();
        if sin_a > 0.0 {
            let inv = 1.0 / sin_a;
            (
                libm::sinf((1.0 - t) * angle) * inv,
                libm::sinf(angle * t) * inv,
            )
        } else {
            (1.0 - t, t)
        }
    } else {
        (1.0 - t, t)
    };
    let wb = wb * sign;
    [
        b[0] * wb + a[0] * wa,
        b[1] * wb + a[1] * wa,
        b[2] * wb + a[2] * wa,
        b[3] * wb + a[3] * wa,
    ]
}

/// Converts radians `(x, y, z)` into a quaternion matching `EmQuat::FromEuler` / `QuatFromEuler`.
pub fn quat_from_euler(x: f32, y: f32, z: f32) -> [f32; 4] {
    let (sx, cx) = libm::sincosf(x * 0.5);
    let (sy, cy) = libm::sincosf(y * 0.5);
    let (sz, cz) = libm::sincosf(z * 0.5);
    [
        cy * sx * cz - sy * cx * sz,
        sy * cx * cz + cy * sx * sz,
        cy * cx * sz - sy * sx * cz,
        cy * cx * cz + sy * sx * sz,
    ]
}

/// Extracts radians `(x, y, z)` from a quaternion matching `QuatToEuler` in `TransformMath.cpp`.
pub fn quat_to_euler(q: [f32; 4]) -> (f32, f32, f32) {
    let len2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    let n = if len2 == 0.0 {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        let inv = 1.0 / len2.sqrt();
        [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
    };
    let (nx, ny, nz, nw) = (n[0], n[1], n[2], n[3]);
    let xz = nx * nz;
    let wx = nw * nx;
    let xx = nx * nx;
    let xy = nx * ny;
    let zz = nz * nz;
    let yz = ny * nz;
    let wy = nw * ny;
    let yy = ny * ny;
    let wz = nw * nz;

    let m00 = 1.0 - (2.0 * yy + 2.0 * zz);
    let m01 = 2.0 * wz + 2.0 * xy;
    let m02 = 2.0 * (xz - wy);
    let c = 1.0 - m02 * m02;
    let y = (-m02).atan2(if c > 0.0 { c.sqrt() } else { 0.0 });

    let length = (m01 * m01 + m00 * m00).sqrt();
    let (cz, sz) = if length != 0.0 {
        (m00 / length, m01 / length)
    } else {
        (1.0, 0.0)
    };
    let m10 = 2.0 * (xy - wz);
    let m11 = 1.0 - (2.0 * xx + 2.0 * zz);
    let m20 = 2.0 * wy + 2.0 * xz;
    let m21 = 2.0 * (yz - wx);
    let x = (m20 * sz - m21 * cz).atan2(m11 * cz - m10 * sz);
    let z = sz.atan2(cz);
    (x, y, z)
}

#[inline]
fn mirror_angle(mode: u32, angle: &mut f32) {
    match mode {
        1 => *angle = -*angle,
        2 => *angle = PI - *angle,
        3 => *angle = -PI - *angle,
        _ => {}
    }
}

#[inline]
fn mirror_euler_angles(angles: &mut [f32; 4], m: EskMirror) {
    mirror_angle(m.rotate_x(), &mut angles[0]);
    mirror_angle(m.rotate_y(), &mut angles[1]);
    mirror_angle(m.rotate_z(), &mut angles[2]);
}

#[inline]
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0] * b[3] + a[3] * b[0] + a[1] * b[2] - a[2] * b[1],
        a[1] * b[3] + a[3] * b[1] + a[2] * b[0] - a[0] * b[2],
        a[2] * b[3] + a[3] * b[2] + a[0] * b[1] - a[1] * b[0],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

// ============================================================================
// XG::Eva::Animation Pose Buffer & Blend Kernels (`Lerp`, `Overwrite`, `Add`)
// ============================================================================

/// Per-node evaluated skeletal pose buffer mirroring `XG::Eva::Animation` (`type == 0`).
///
/// Tracks per-node channel validity flags (`FLAG_TRANSLATE | FLAG_ROTATE | FLAG_SCALE`)
/// alongside the bone names and bind transforms of the owning skeleton, enabling
/// exact cross-skeleton `Lerp`, `Overwrite`, and `Add` blending.
#[derive(Debug, Clone)]
pub struct AnimationPose {
    pub bone_names: Vec<String>,
    pub bind: Vec<BoneTransform>,
    pub flags: Vec<u32>,
    pub transforms: Vec<BoneTransform>,
    by_name_upper: HashMap<String, usize>,
}

impl AnimationPose {
    pub fn from_skeleton(esk: &Esk) -> Self {
        let count = esk.bones.len();
        let bone_names: Vec<String> = esk.bones.iter().map(|b| b.name.clone()).collect();
        let bind: Vec<BoneTransform> = esk.bones.iter().map(|b| b.relative).collect();
        let by_name_upper = bone_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.to_ascii_uppercase(), i))
            .collect();
        Self {
            bone_names,
            bind,
            flags: vec![0; count],
            transforms: vec![BoneTransform::default(); count],
            by_name_upper,
        }
    }

    pub fn clear_flags(&mut self) {
        self.flags.fill(0);
    }

    #[inline]
    pub fn find_node(&self, name: &str) -> Option<usize> {
        self.by_name_upper.get(&name.to_ascii_uppercase()).copied()
    }

    /// Copies pose channels from `src` mapped by bone name (`Animation::Copy`).
    pub fn copy_from(&mut self, src: &AnimationPose) {
        for i in 0..self.bone_names.len() {
            if let Some(si) = src.find_node(&self.bone_names[i]) {
                self.flags[i] = src.flags[si];
                self.transforms[i] = src.transforms[si];
            } else {
                self.flags[i] = 0;
            }
        }
    }

    /// Blends `a` and `b` by `weight` into `self` (`animationLerp` in `Animation.cpp`).
    /// Channels present in only one source fall back to that source's bind pose.
    pub fn lerp_from(
        &mut self,
        a: &AnimationPose,
        b: &AnimationPose,
        weight: f32,
        preserve_node_flag: bool,
    ) {
        if weight <= 0.0 {
            self.copy_from(a);
            return;
        }
        if weight >= 1.0 {
            self.copy_from(b);
            return;
        }
        for i in 0..self.bone_names.len() {
            let name = &self.bone_names[i];
            match (a.find_node(name), b.find_node(name)) {
                (Some(ai), Some(bi)) => {
                    let af = a.flags[ai];
                    let bf = b.flags[bi];
                    let flag = af | bf;
                    let a_rest = a.bind[ai];
                    let b_rest = b.bind[bi];
                    let a_pose = a.transforms[ai];
                    let b_pose = b.transforms[bi];

                    if (flag & FLAG_TRANSLATE) != 0 {
                        let va = if (af & FLAG_TRANSLATE) != 0 {
                            a_pose.position
                        } else {
                            a_rest.position
                        };
                        let vb = if (bf & FLAG_TRANSLATE) != 0 {
                            b_pose.position
                        } else {
                            b_rest.position
                        };
                        self.transforms[i].position = lerp4(va, vb, weight);
                    }
                    let rot_mask = FLAG_ROTATE | FLAG_EULER;
                    if (flag & rot_mask) != 0 {
                        let ra = if (af & rot_mask) != 0 {
                            a_pose.rotation
                        } else {
                            a_rest.rotation
                        };
                        let rb = if (bf & rot_mask) != 0 {
                            b_pose.rotation
                        } else {
                            b_rest.rotation
                        };
                        self.transforms[i].rotation = quat_slerp(ra, rb, weight);
                    }
                    if (flag & FLAG_SCALE) != 0 {
                        let sa = if (af & FLAG_SCALE) != 0 {
                            a_pose.scale
                        } else {
                            a_rest.scale
                        };
                        let sb = if (bf & FLAG_SCALE) != 0 {
                            b_pose.scale
                        } else {
                            b_rest.scale
                        };
                        self.transforms[i].scale = lerp4(sa, sb, weight);
                    }
                    self.flags[i] = flag;
                }
                _ if !preserve_node_flag => {
                    self.flags[i] = 0;
                }
                _ => {}
            }
        }
    }

    /// Overwrites channels present in `b` over `a` weighted by `weight` (`animationOverwrite`).
    /// Channels missing from `b` retain `a` untouched.
    pub fn overwrite_from(
        &mut self,
        a: &AnimationPose,
        b: &AnimationPose,
        weight: f32,
        preserve_node_flag: bool,
    ) {
        if weight <= 0.0 {
            self.copy_from(a);
            return;
        }
        for i in 0..self.bone_names.len() {
            let name = &self.bone_names[i];
            match (a.find_node(name), b.find_node(name)) {
                (Some(ai), Some(bi)) => {
                    let af = a.flags[ai];
                    let bf = b.flags[bi];
                    let flag = af | bf;
                    let a_rest = a.bind[ai];
                    let a_pose = a.transforms[ai];
                    let b_pose = b.transforms[bi];

                    if (flag & FLAG_TRANSLATE) != 0 {
                        let va = if (af & FLAG_TRANSLATE) != 0 {
                            a_pose.position
                        } else {
                            a_rest.position
                        };
                        self.transforms[i].position = if (bf & FLAG_TRANSLATE) != 0 {
                            lerp4(va, b_pose.position, weight)
                        } else {
                            va
                        };
                    }
                    let rot_mask = FLAG_ROTATE | FLAG_EULER;
                    if (flag & rot_mask) != 0 {
                        let ra = if (af & rot_mask) != 0 {
                            a_pose.rotation
                        } else {
                            a_rest.rotation
                        };
                        self.transforms[i].rotation = if (bf & rot_mask) != 0 {
                            quat_slerp(ra, b_pose.rotation, weight)
                        } else {
                            ra
                        };
                    }
                    if (flag & FLAG_SCALE) != 0 {
                        let sa = if (af & FLAG_SCALE) != 0 {
                            a_pose.scale
                        } else {
                            a_rest.scale
                        };
                        self.transforms[i].scale = if (bf & FLAG_SCALE) != 0 {
                            lerp4(sa, b_pose.scale, weight)
                        } else {
                            sa
                        };
                    }
                    self.flags[i] = flag;
                }
                _ if !preserve_node_flag => {
                    self.flags[i] = 0;
                }
                _ => {}
            }
        }
    }

    /// Additively layers `b` onto `a` scaled by `weight` (`animationAdd` in `Animation.cpp`).
    pub fn add_from(
        &mut self,
        a: &AnimationPose,
        b: &AnimationPose,
        weight: f32,
        preserve_node_flag: bool,
    ) {
        if weight <= 0.0 {
            self.copy_from(a);
            return;
        }
        for i in 0..self.bone_names.len() {
            let name = &self.bone_names[i];
            match (a.find_node(name), b.find_node(name)) {
                (Some(ai), Some(bi)) => {
                    let af = a.flags[ai];
                    let bf = b.flags[bi];
                    let flag = af | bf;
                    let a_rest = a.bind[ai];
                    let a_pose = a.transforms[ai];
                    let b_pose = b.transforms[bi];

                    if (flag & FLAG_TRANSLATE) != 0 {
                        let va = if (af & FLAG_TRANSLATE) != 0 {
                            a_pose.position
                        } else {
                            a_rest.position
                        };
                        self.transforms[i].position = if (bf & FLAG_TRANSLATE) != 0 {
                            [
                                va[0] + weight * b_pose.position[0],
                                va[1] + weight * b_pose.position[1],
                                va[2] + weight * b_pose.position[2],
                                va[3] + weight * b_pose.position[3],
                            ]
                        } else {
                            va
                        };
                    }
                    let rot_mask = FLAG_ROTATE | FLAG_EULER;
                    if (flag & rot_mask) != 0 {
                        let ra = if (af & rot_mask) != 0 {
                            a_pose.rotation
                        } else {
                            a_rest.rotation
                        };
                        self.transforms[i].rotation = if (bf & rot_mask) != 0 {
                            let target = quat_mul(b_pose.rotation, ra);
                            quat_slerp(ra, target, weight)
                        } else {
                            ra
                        };
                    }
                    if (flag & FLAG_SCALE) != 0 {
                        let sa = if (af & FLAG_SCALE) != 0 {
                            a_pose.scale
                        } else {
                            a_rest.scale
                        };
                        self.transforms[i].scale = if (bf & FLAG_SCALE) != 0 {
                            [
                                sa[0] + weight * b_pose.scale[0],
                                sa[1] + weight * b_pose.scale[1],
                                sa[2] + weight * b_pose.scale[2],
                                sa[3] + weight * b_pose.scale[3],
                            ]
                        } else {
                            sa
                        };
                    }
                    self.flags[i] = flag;
                }
                _ if !preserve_node_flag => {
                    self.flags[i] = 0;
                }
                _ => {}
            }
        }
    }
}

#[inline]
fn lerp4(a: [f32; 4], b: [f32; 4], w: f32) -> [f32; 4] {
    [
        (b[0] - a[0]) * w + a[0],
        (b[1] - a[1]) * w + a[1],
        (b[2] - a[2]) * w + a[2],
        (b[3] - a[3]) * w + a[3],
    ]
}

// ============================================================================
// XG::Eva::AnimationSequencer (`Animation.cpp`)
// ============================================================================

/// Stateful `#EAN` clip player matching `XG::Eva::AnimationSequencer`.
#[derive(Debug, Clone)]
pub struct AnimationSequencer {
    pub clip_id: Option<usize>,
    pub param: u16,
    pub end_frame: f32,
    pub frame: f32,
    pub looped: bool,
    pub mirrored: bool,
    pub pose: AnimationPose,
}

impl AnimationSequencer {
    pub fn new(ean: &Ean) -> Self {
        Self {
            clip_id: None,
            param: 0,
            end_frame: 0.0,
            frame: 0.0,
            looped: false,
            mirrored: false,
            pose: AnimationPose::from_skeleton(&ean.skeleton),
        }
    }

    pub fn set_id(&mut self, ean: &Ean, id: usize) {
        if self.clip_id == Some(id) {
            return;
        }
        if let Some(clip) = ean.clip(id) {
            self.clip_id = Some(id);
            self.end_frame = clip.end_frame();
            self.param = clip.param;
        } else {
            self.clip_id = None;
            self.end_frame = 0.0;
            self.param = 0;
        }
        self.frame = 0.0;
    }

    /// Sets playback frame with exact `AnimationSequencer::SetFrame` wrapping/clamping.
    pub fn set_frame(&mut self, frame: f32) {
        if frame == self.frame {
            return;
        }
        if self.end_frame > 0.0 {
            if self.looped {
                let mut wrapped = frame % self.end_frame;
                if wrapped < 0.0 {
                    wrapped += self.end_frame;
                }
                self.frame = wrapped;
            } else {
                self.frame = frame.clamp(0.0, self.end_frame);
            }
        }
    }

    pub fn add_frame(&mut self, delta: f32) {
        self.set_frame(self.frame + delta);
    }

    /// Evaluates the active clip at `self.frame` into `self.pose`
    /// (`AnimationSequencer::Calculate` + `evaluateEanPose` / `sampleEanPose`).
    pub fn calculate(&mut self, ean: &Ean) -> bool {
        let Some(clip) = self.clip_id.and_then(|id| ean.clip(id)) else {
            return false;
        };
        if ean.anim_type != 0 {
            return false;
        }
        self.pose.clear_flags();

        let mirrors = if self.mirrored && !ean.skeleton.mirrors.is_empty() {
            Some(ean.skeleton.mirrors.as_slice())
        } else {
            None
        };

        let at_first = (self.frame as u32) == 0 && self.frame <= 0.0;
        let at_last = clip.frame_count > 0 && (self.frame as u32) >= clip.frame_count - 1;
        let node_num = self.pose.flags.len();

        for node in &clip.nodes {
            if node.bone_index >= node_num {
                continue;
            }
            let mirror = mirrors.and_then(|m| m.get(node.bone_index).copied());
            let dst_idx = match mirror {
                Some(m) if m.node_index >= 0 && (m.node_index as usize) < node_num => {
                    m.node_index as usize
                }
                _ => node.bone_index,
            };

            let flags = &mut self.pose.flags[dst_idx];
            let pose = &mut self.pose.transforms[dst_idx];

            if let Some(ref track) = node.position {
                let val = if at_first {
                    track.first_value()
                } else if at_last {
                    track.last_value()
                } else {
                    track.sample_vec4(self.frame)
                };
                if let Some(mut v) = val {
                    if let Some(m) = mirror {
                        if m.translate_x() != 0 {
                            v[0] = -v[0];
                        }
                        if m.translate_y() != 0 {
                            v[1] = -v[1];
                        }
                        if m.translate_z() != 0 {
                            v[2] = -v[2];
                        }
                    }
                    pose.position = v;
                    *flags |= FLAG_TRANSLATE;
                }
            }

            if let Some(ref track) = node.rotation {
                let val = if at_first {
                    track.first_value()
                } else if at_last {
                    track.last_value()
                } else {
                    track.sample_quat(self.frame)
                };
                if let Some(mut q) = val {
                    if let Some(m) = mirror {
                        let (mut ex, mut ey, mut ez) = quat_to_euler(q);
                        mirror_angle(m.rotate_x(), &mut ex);
                        mirror_angle(m.rotate_y(), &mut ey);
                        mirror_angle(m.rotate_z(), &mut ez);
                        q = quat_from_euler(ex, ey, ez);
                    }
                    pose.rotation = q;
                    *flags |= FLAG_ROTATE;
                }
            }

            if let Some(ref track) = node.scale {
                let val = if at_first {
                    track.first_value()
                } else if at_last {
                    track.last_value()
                } else {
                    track.sample_vec4(self.frame)
                };
                if let Some(v) = val {
                    pose.scale = v;
                    *flags |= FLAG_SCALE;
                }
            }

            if let Some(ref track) = node.euler {
                let val = if at_first {
                    track.first_value().map(|mut a| {
                        if let Some(m) = mirror {
                            mirror_euler_angles(&mut a, m);
                        }
                        quat_from_euler(a[0], a[1], a[2])
                    })
                } else if at_last {
                    track.last_value().map(|mut a| {
                        if let Some(m) = mirror {
                            mirror_euler_angles(&mut a, m);
                        }
                        quat_from_euler(a[0], a[1], a[2])
                    })
                } else {
                    track.sample_euler_quat(self.frame, mirror)
                };
                if let Some(q) = val {
                    pose.rotation = q;
                    *flags |= FLAG_EULER;
                }
            }
        }

        true
    }

    /// Queries the current translation of `bone_index` (`AnimationSequencer::CalcNodeCurrentPosition`).
    /// Used by `MobBody` / `MobAction` to extract root-motion displacement on `b_C_Base` / `b_C_Pelvis`.
    pub fn calc_node_current_position(&self, ean: &Ean, bone_index: usize) -> Vec3 {
        let Some(clip) = self.clip_id.and_then(|id| ean.clip(id)) else {
            return Vec3::ZERO;
        };
        clip.node_by_index(bone_index)
            .and_then(|n| n.position.as_ref())
            .and_then(|t| t.sample_vec3(self.frame))
            .unwrap_or(Vec3::ZERO)
    }

    /// Queries the end-frame translation of `bone_index` (`AnimationSequencer::CalcNodeEndPosition`).
    pub fn calc_node_end_position(&self, ean: &Ean, bone_index: usize) -> Vec3 {
        let Some(clip) = self.clip_id.and_then(|id| ean.clip(id)) else {
            return Vec3::ZERO;
        };
        clip.node_by_index(bone_index)
            .and_then(|n| n.position.as_ref())
            .and_then(|t| t.last_value())
            .map(|v| Vec3::new(v[0], v[1], v[2]))
            .unwrap_or(Vec3::ZERO)
    }
}

// ============================================================================
// Cross-fade Blender (`CharaAnimation` / `BacType00Animation::m_blendTime20`)
// ============================================================================

/// Cross-fades from a captured previous pose into the active pose over `blend_duration` seconds.
#[derive(Debug, Clone)]
pub struct AnimLayerBlender {
    prev_pose: Option<AnimationPose>,
    blend_elapsed: f32,
    blend_duration: f32,
    out_pose: AnimationPose,
}

impl AnimLayerBlender {
    pub fn new(esk: &Esk) -> Self {
        Self {
            prev_pose: None,
            blend_elapsed: 0.0,
            blend_duration: 0.0,
            out_pose: AnimationPose::from_skeleton(esk),
        }
    }

    /// Snapshots the current blended pose and starts a linear cross-fade over `duration_sec`.
    pub fn start_transition(&mut self, duration_sec: f32) {
        if duration_sec > 0.0 {
            self.prev_pose = Some(self.out_pose.clone());
            self.blend_elapsed = 0.0;
            self.blend_duration = duration_sec;
        } else {
            self.prev_pose = None;
            self.blend_elapsed = 0.0;
            self.blend_duration = 0.0;
        }
    }

    /// Blends by a weight kept elsewhere: `weight` of `current`, the rest of
    /// the captured pose. The `root` bone is not blended, it stands where
    /// `current` has it (`Chara::vf02`, 0x140284ff0).
    pub fn evaluate_at(
        &mut self,
        current: &AnimationPose,
        weight: f32,
        root: &str,
    ) -> &AnimationPose {
        if weight >= 1.0 {
            self.prev_pose = None;
        }
        let Some(prev) = &mut self.prev_pose else {
            self.out_pose.copy_from(current);
            return &self.out_pose;
        };
        if let (Some(to), Some(from)) = (prev.find_node(root), current.find_node(root)) {
            prev.transforms[to].position = current.transforms[from].position;
        }
        self.out_pose
            .lerp_from(prev, current, weight.max(0.0), false);
        &self.out_pose
    }

    /// Keeps the last pose drawn for [`Self::evaluate_at`] to blend from.
    pub fn capture(&mut self) {
        self.prev_pose = Some(self.out_pose.clone());
    }

    /// Puts the bones that `pose` animates into the pose that
    /// [`Self::evaluate_at`] blends from.
    pub fn overwrite_captured(&mut self, pose: &AnimationPose) {
        let Some(prev) = &mut self.prev_pose else {
            return;
        };
        for (i, name) in pose.bone_names.iter().enumerate() {
            let mask = pose.flags[i];
            if let Some(to) = prev.find_node(name).filter(|_| mask != 0) {
                mix_channels(&mut prev.transforms[to], mask, &pose.transforms[i], 1.0);
                prev.flags[to] |= mask;
            }
        }
    }

    /// Advances the blend timer by `dt_sec` and produces the blended output pose.
    pub fn evaluate(&mut self, current: &AnimationPose, dt_sec: f32) -> &AnimationPose {
        if let Some(ref prev) = self.prev_pose {
            self.blend_elapsed += dt_sec.max(0.0);
            if self.blend_duration > 0.0 && self.blend_elapsed < self.blend_duration {
                let w = (self.blend_elapsed / self.blend_duration).clamp(0.0, 1.0);
                self.out_pose.lerp_from(prev, current, w, false);
                return &self.out_pose;
            }
            self.prev_pose = None;
        }
        self.out_pose.copy_from(current);
        &self.out_pose
    }
}

// ============================================================================
// SkeletonAnimator::Visit & Skinning Palette Evaluation (`SkeletonMotioner.cpp`)
// ============================================================================

/// Applies an evaluated [`AnimationPose`] onto `esk` (`SkeletonAnimator::Visit`),
/// computes global transforms + `ESK_SOLVER_MERGE` twist solvers, and returns the
/// skinning palette (`pose_world * inv_bind`).
///
/// Note on XV2 `#EAN` composition:
/// - In `xgcore/Eva/SkeletonMotioner.cpp`, `SkeletonAnimator::Visit` copies animated
///   channels directly into `local[i]` when the channel bit is set, and falls back to
///   `bind[i]` otherwise.
/// - Wait: for bones whose `#EAN` track stores offsets vs. absolute local values,
///   `Chara.cpp` evaluates `AnimationSequencer` directly and passes it to `SkeletonAnimator`
///   when `pose_mode` is `Direct`; for relative/additive clips (`EanComposition::RelativeBind`),
///   `position` adds onto `bind.position`, `rotation` multiplies `bind.rotation * q`,
///   and `scale` multiplies `bind.scale * s`.
///
/// `layers` are laid over that in order, as `Chara::vf02` lays the tail and the
/// face over the body. `bend` turns one more bone, in its own axes, on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EanComposition {
    /// Direct channel replacement matching `XG::Eva::SkeletonAnimator::Visit`
    /// (`local = (mask & bit) ? anim : bind`).
    Direct,
    /// Relative to skeleton bind pose (`bind + dp`, `bind * dr`, `bind * ds`).
    RelativeBind,
}

/// Moves the channels in `mask` by `weight` of the way to `to`.
fn mix_channels(t: &mut BoneTransform, mask: u32, to: &BoneTransform, weight: f32) {
    let weight = weight.clamp(0.0, 1.0);
    if mask & FLAG_TRANSLATE != 0 {
        t.position = lerp4(t.position, to.position, weight);
    }
    if mask & (FLAG_ROTATE | FLAG_EULER) != 0 {
        t.rotation = quat_slerp(t.rotation, to.rotation, weight);
    }
    if mask & FLAG_SCALE != 0 {
        t.scale = lerp4(t.scale, to.scale, weight);
    }
}

/// A pose that only has some of the bones, laid over the others.
#[derive(Debug, Clone, Copy)]
pub struct PoseLayer<'a> {
    pub pose: &'a AnimationPose,
    /// How far the bones are on the way to `pose`, from 0 to 1.
    pub weight: f32,
    /// Where they come from, if not from where the layers below have them.
    pub from: Option<&'a AnimationPose>,
}

pub fn apply_pose_to_skeleton(
    esk: &Esk,
    inv_bind: &[Mat4],
    pose: &AnimationPose,
    composition: EanComposition,
    layers: &[PoseLayer],
    scales: &[(usize, [f32; 3])],
    bend: Option<(usize, Quat)>,
) -> Vec<Mat4> {
    let mut local = Vec::with_capacity(esk.bones.len());
    for bone in &esk.bones {
        let mut t = bone.relative;
        if let Some(ni) = pose.find_node(&bone.name) {
            let mask = pose.flags[ni];
            let v = pose.transforms[ni];
            match composition {
                EanComposition::Direct => {
                    if (mask & FLAG_TRANSLATE) != 0 {
                        t.position = v.position;
                    }
                    if (mask & (FLAG_ROTATE | FLAG_EULER)) != 0 {
                        t.rotation = v.rotation;
                    }
                    if (mask & FLAG_SCALE) != 0 {
                        t.scale = v.scale;
                    }
                }
                EanComposition::RelativeBind => {
                    if (mask & FLAG_TRANSLATE) != 0 {
                        t.position = [
                            t.position[0] + v.position[0],
                            t.position[1] + v.position[1],
                            t.position[2] + v.position[2],
                            t.position[3],
                        ];
                    }
                    if (mask & (FLAG_ROTATE | FLAG_EULER)) != 0 {
                        let r = (t.rot_quat().normalize() * v.rot_quat().normalize()).normalize();
                        t.rotation = [r.x, r.y, r.z, r.w];
                    }
                    if (mask & FLAG_SCALE) != 0 {
                        t.scale = [
                            t.scale[0] * v.scale[0],
                            t.scale[1] * v.scale[1],
                            t.scale[2] * v.scale[2],
                            t.scale[3],
                        ];
                    }
                }
            }
        }
        local.push(t);
    }
    for layer in layers {
        let bones = layer.pose.bone_names.iter();
        let values = layer.pose.flags.iter().zip(&layer.pose.transforms);
        for (name, (&mask, v)) in bones.zip(values) {
            let Some(i) = esk.find_bone_index(name).filter(|_| mask != 0) else {
                continue;
            };
            if let Some(from) = layer.from.filter(|_| layer.weight < 1.0)
                && let Some(at) = from.find_node(name)
            {
                let shared = mask & from.flags[at];
                mix_channels(&mut local[i], shared, &from.transforms[at], 1.0);
            }
            mix_channels(&mut local[i], mask, v, layer.weight);
        }
    }
    // `CharaResourceBase::vf58`: the body of a created character.
    for &(bone, scale) in scales {
        if let Some(t) = local.get_mut(bone) {
            for (own, factor) in t.scale.iter_mut().zip(scale) {
                *own *= factor;
            }
        }
    }
    if let Some((bone, turn)) = bend
        && let Some(t) = local.get_mut(bone)
    {
        t.rotation = (t.rot_quat() * turn).to_array();
    }

    let globals = esk.compute_global_transforms(&local);
    globals
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let ib = inv_bind.get(i).copied().unwrap_or(Mat4::IDENTITY);
            g.to_mat4() * ib
        })
        .collect()
}

/// Convenience wrapper evaluating a single clip onto `esk` at `frame` using exact
/// `XG::Eva::SkeletonAnimator::Visit` direct channel replacement (falling back to
/// each bone's bind transform for channels absent from the clip).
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
        let mut t = bone.relative;
        if let Some(node) = clip.and_then(|c| c.node(&bone.name)) {
            if let Some(p) = node
                .position
                .as_ref()
                .and_then(|tr| tr.sample_vec4(wrapped_frame))
            {
                t.position = p;
            }
            if let Some(r) = node
                .rotation
                .as_ref()
                .and_then(|tr| tr.sample_quat(wrapped_frame))
                .or_else(|| {
                    node.euler
                        .as_ref()
                        .and_then(|tr| tr.sample_euler_quat(wrapped_frame, None))
                })
            {
                t.rotation = r;
            }
            if let Some(s) = node
                .scale
                .as_ref()
                .and_then(|tr| tr.sample_vec4(wrapped_frame))
            {
                t.scale = s;
            }
        }
        local.push(t);
    }

    let globals = esk.compute_global_transforms(&local);
    globals
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let ib = inv_bind.get(i).copied().unwrap_or(Mat4::IDENTITY);
            g.to_mat4() * ib
        })
        .collect()
}

// ============================================================================
// XG::Eva::EmMotion Curve Evaluators (`EmMotion.cpp`)
// ============================================================================

/// Interpolation mode encoded in `EmMotionTrack::flags` bits 2..3 (`EmMotion::m_method`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmCurveMethod {
    /// `0` — Cubic Hermite (`EmMotion::efcCalcCurveByHermite`).
    Hermite = 0,
    /// `4` — Constant / step (`EmMotion::efcCalcCurveByConstant`).
    Constant = 4,
    /// `8` — Linear (`EmMotion::efcCalcCurveByLinear`).
    Linear = 8,
}

/// One curve segment matching `XG::Eva::EmFunctionCurve` in `EmMotion.h`.
#[derive(Debug, Clone, Copy)]
pub struct EmFunctionCurve {
    pub p0: Vec4,
    pub m0: Vec4,
    pub t0: Vec4,
    pub p1: Vec4,
    pub m1: Vec4,
    pub t1: Vec4,
}

impl EmFunctionCurve {
    /// Evaluates the segment at `frame` identically to `EmMotion::efcCalcCurve`.
    pub fn evaluate(&self, method: EmCurveMethod, frame: f32) -> Vec4 {
        match method {
            EmCurveMethod::Constant => self.p0,
            EmCurveMethod::Linear => {
                let t = Vec4::splat(frame);
                let dt = self.t1 - self.t0;
                let safe_dt = Vec4::select(dt.abs().cmplt(Vec4::splat(1e-7)), Vec4::ONE, dt);
                (self.p1 - self.p0) * (t - self.t0) / safe_dt + self.p0
            }
            EmCurveMethod::Hermite => {
                let t = Vec4::splat(frame);
                let dt = self.t1 - self.t0;
                let safe_dt = Vec4::select(dt.abs().cmplt(Vec4::splat(1e-7)), Vec4::ONE, dt);
                let d = t - self.t0;
                let s = d / safe_dt;
                let dp = self.p0 - self.p1;
                let s1 = s - Vec4::ONE;
                let ss = s * s;
                let sds1 = s * d * s1;
                let s1d = s1 * d;
                let coeff = (s1 + s1) - Vec4::ONE;
                let value = self.p0 + (coeff * ss) * dp;
                value + (sds1 - s1d) * self.m0 + self.m1 * sds1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_file_is_parsed_once() {
        let mut file = b"#EAN".to_vec();
        file.resize(0x20, 0);
        let eans = SharedEans::default();
        let first = eans.parse("CMN.ean", &file).unwrap();
        let again = eans.parse("CMN.ean", &file).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        let other = eans.parse("GOK.ean", &file).unwrap();
        assert!(!Arc::ptr_eq(&first, &other));
        assert!(eans.parse("broken.ean", b"no").is_err());
    }

    #[test]
    fn euler_roundtrip_matches_xgcore() {
        let (x, y, z) = (0.35f32, -0.52f32, 0.81f32);
        let q = quat_from_euler(x, y, z);
        let (rx, ry, rz) = quat_to_euler(q);
        assert!((rx - x).abs() < 1e-4, "x: {rx} vs {x}");
        assert!((ry - y).abs() < 1e-4, "y: {ry} vs {y}");
        assert!((rz - z).abs() < 1e-4, "z: {rz} vs {z}");
    }

    #[test]
    fn hermite_curve_matches_endpoints_and_midpoint() {
        let c = EmFunctionCurve {
            p0: Vec4::splat(0.0),
            m0: Vec4::splat(0.0),
            t0: Vec4::splat(0.0),
            p1: Vec4::splat(10.0),
            m1: Vec4::splat(0.0),
            t1: Vec4::splat(10.0),
        };
        assert!((c.evaluate(EmCurveMethod::Hermite, 0.0).x - 0.0).abs() < 1e-5);
        assert!((c.evaluate(EmCurveMethod::Hermite, 5.0).x - 5.0).abs() < 1e-5);
        assert!((c.evaluate(EmCurveMethod::Hermite, 10.0).x - 10.0).abs() < 1e-5);
        assert!((c.evaluate(EmCurveMethod::Linear, 2.5).x - 2.5).abs() < 1e-5);
        assert!((c.evaluate(EmCurveMethod::Constant, 7.0).x - 0.0).abs() < 1e-5);
    }

    #[test]
    fn a_layer_moves_only_the_bones_it_animates() {
        let mut esk = Esk::default();
        for (name, parent) in [("b_C_Pelvis", None), ("x_T_Tail1", Some(0))] {
            esk.bones.push(crate::esk::Bone {
                name: name.into(),
                parent,
                child: None,
                sibling: None,
                relative: BoneTransform::default(),
                inv_bind: None,
            });
        }
        let mut body = AnimationPose::from_skeleton(&esk);
        body.flags[0] = FLAG_TRANSLATE;
        body.transforms[0].position = [0.0, 1.0, 0.0, 1.0];
        // Banks write the names of the bones their own way.
        let mut tail_esk = Esk::default();
        tail_esk.bones.push(crate::esk::Bone {
            name: "X_T_TAIL1".into(),
            parent: None,
            ..esk.bones[1].clone()
        });
        let mut tail = AnimationPose::from_skeleton(&tail_esk);
        tail.flags[0] = FLAG_ROTATE;
        tail.transforms[0].rotation = quat_from_euler(1.0, 0.0, 0.0);

        let inv_bind = [Mat4::IDENTITY; 2];
        let turn = |layer: Option<(&AnimationPose, f32, Option<&AnimationPose>)>| {
            let layer = layer.map(|(pose, weight, from)| PoseLayer { pose, weight, from });
            let layers = layer.as_slice();
            let how = EanComposition::Direct;
            let skin = apply_pose_to_skeleton(&esk, &inv_bind, &body, how, layers, &[], None);
            assert_eq!(skin[0].w_axis.y, 1.0);
            assert_eq!(skin[1].w_axis.y, 1.0);
            Quat::from_mat4(&skin[1]).to_axis_angle().1
        };
        assert!(turn(None).abs() < 1e-3);
        assert!((turn(Some((&tail, 0.5, None))) - 0.5).abs() < 1e-3);
        assert!((turn(Some((&tail, 1.0, None))) - 1.0).abs() < 1e-3);
        // Coming from a pose of its own instead of the body's.
        let mut before = tail.clone();
        before.transforms[0].rotation = quat_from_euler(0.6, 0.0, 0.0);
        assert!((turn(Some((&tail, 0.5, Some(&before)))) - 0.8).abs() < 1e-3);
        assert!((turn(Some((&tail, 1.0, Some(&before)))) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn animation_pose_lerp_and_overwrite() {
        let mut esk = Esk::default();
        esk.bones.push(crate::esk::Bone {
            name: "b_C_Pelvis".into(),
            parent: None,
            child: None,
            sibling: None,
            relative: BoneTransform::default(),
            inv_bind: None,
        });
        let mut a = AnimationPose::from_skeleton(&esk);
        let mut b = AnimationPose::from_skeleton(&esk);
        let mut out = AnimationPose::from_skeleton(&esk);

        a.flags[0] = FLAG_TRANSLATE;
        a.transforms[0].position = [0.0, 1.0, 0.0, 1.0];
        b.flags[0] = FLAG_TRANSLATE;
        b.transforms[0].position = [2.0, 3.0, 4.0, 1.0];

        out.lerp_from(&a, &b, 0.25, false);
        assert_eq!(out.flags[0], FLAG_TRANSLATE);
        assert!((out.transforms[0].position[0] - 0.5).abs() < 1e-6);
        assert!((out.transforms[0].position[1] - 1.5).abs() < 1e-6);
        assert!((out.transforms[0].position[2] - 1.0).abs() < 1e-6);

        // Overwrite when b does not animate translate keeps a intact.
        b.flags[0] = 0;
        out.overwrite_from(&a, &b, 0.75, false);
        assert!((out.transforms[0].position[1] - 1.0).abs() < 1e-6);
    }
}
