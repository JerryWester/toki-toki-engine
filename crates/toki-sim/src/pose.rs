//! Bone positions for the sim: just enough of a fighter's skeleton to place
//! the hitboxes that follow a bone.
//!
//! The renderer poses the whole skeleton with the same clip and frame. The
//! sim keeps only the bones a hitbox can name and their parents, and samples
//! them on demand.
//!
//! Not modeled: cross-fades between actions (the pose snaps to the new
//! clip), layered face or upper-body clips, and the helper-bone solvers,
//! which only move twist bones.

use std::sync::Arc;

use glam::Quat;
use toki_formats::ean::EanNode;
use toki_formats::esk::{BoneTransform, Esk};

/// Body slots (`Chara::m_node_slot4e0`), which BAC items use to name bones.
/// `Chara` finds these bones by name, from the exe's table at 0x14148a2f0.
const SLOT_BONES: [&str; 35] = [
    "b_C_Base",
    "b_C_Chest",
    "b_C_Head",
    "b_C_Neck1",
    "b_C_Pelvis",
    "b_C_Spine1",
    "b_C_Spine2",
    "b_R_Hand",
    "b_L_Hand",
    "b_R_Elbow",
    "b_L_Elbow",
    "b_R_Shoulder",
    "b_L_Shoulder",
    "b_R_Foot",
    "b_L_Foot",
    "b_R_Knee",
    "b_L_Knee",
    "g_C_Head",
    "g_C_Pelvis",
    "g_L_Foot",
    "g_L_Hand",
    "g_R_Foot",
    "g_R_Hand",
    "g_x_CAM",
    "g_x_LND",
    "h_L_Thumb3",
    "h_L_Index3",
    "h_L_Middle3",
    "h_L_Ring3",
    "h_L_Pinky3",
    "h_R_Thumb3",
    "h_R_Index3",
    "h_R_Middle3",
    "h_R_Ring3",
    "h_R_Pinky3",
];

/// Slot of `b_C_Base`, the bone that stands at the fighter's feet.
pub const SLOT_BASE: u16 = 0;
/// Slot of `b_C_Chest`, which bends to what the fighter aims at.
pub const SLOT_CHEST: u16 = 1;
/// Slot of `b_C_Pelvis`, about which the body tilts.
pub const SLOT_PELVIS: u16 = 4;

#[derive(Debug, Clone)]
struct RigBone {
    name: String,
    /// Always an earlier bone.
    parent: Option<usize>,
    bind: BoneTransform,
    /// How much larger than usual a created character has it.
    scale: [f32; 3],
}

/// The bones of a skeleton that [`SLOT_BONES`] names, and their parents.
#[derive(Debug, Clone)]
pub struct Rig {
    bones: Vec<RigBone>,
    slots: [Option<usize>; SLOT_BONES.len()],
}

impl Rig {
    pub fn from_esk(esk: &Esk) -> Self {
        Self::with_scales(esk, &[])
    }

    /// `scales` are bones by their index that are larger or smaller than in
    /// the skeleton (`CharaResourceBase::vf58`).
    pub fn with_scales(esk: &Esk, scales: &[(usize, [f32; 3])]) -> Self {
        let mut rig = Self {
            bones: Vec::new(),
            slots: [None; SLOT_BONES.len()],
        };
        for (slot, name) in SLOT_BONES.iter().enumerate() {
            rig.slots[slot] = esk.find_bone_index(name).map(|i| rig.add(esk, scales, i));
        }
        rig
    }

    /// Adds bone `index` after its parents; returns its index in the rig.
    fn add(&mut self, esk: &Esk, scales: &[(usize, [f32; 3])], index: usize) -> usize {
        // From the bone up to its root. A broken file could hold a cycle.
        let mut chain = vec![index];
        while let Some(p) = esk.bones[chain[chain.len() - 1]].parent {
            if chain.contains(&p) {
                break;
            }
            chain.push(p);
        }
        let mut parent = None;
        for i in chain.into_iter().rev() {
            let bone = &esk.bones[i];
            let scale = scales.iter().find(|(index, _)| *index == i);
            parent = Some(self.bone(&bone.name).unwrap_or_else(|| {
                self.bones.push(RigBone {
                    name: bone.name.clone(),
                    parent,
                    bind: bone.relative,
                    scale: scale.map_or([1.0; 3], |(_, scale)| *scale),
                });
                self.bones.len() - 1
            }));
        }
        parent.expect("the chain holds at least the bone itself")
    }

    /// Index of the bone called `name`, ignoring case like the game.
    pub fn bone(&self, name: &str) -> Option<usize> {
        self.bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(name))
    }

    /// The bone in a body slot.
    pub fn slot(&self, slot: u16) -> Option<usize> {
        *self.slots.get(slot as usize)?
    }

    /// `bone`'s transform in character space with `tracks` (by rig bone) at
    /// `frame`. A channel without a track keeps its bind value
    /// (`SkeletonAnimator::Visit`). `pinned` holds the axes (bits 0, 1, 2)
    /// on which `b_C_Base` moves the fighter instead of the pose. `bend`
    /// turns the chest and all that hangs on it.
    pub fn global(
        &self,
        bone: usize,
        tracks: &[(usize, Arc<EanNode>)],
        frame: f32,
        pinned: u32,
        bend: Quat,
    ) -> BoneTransform {
        self.compose(bone, bend, |i| self.local(i, tracks, frame, pinned, false))
    }

    /// Like [`Self::global`], but matches tracks by bone name (case-insensitive)
    /// so clips borrowed from another fighter's `AnimBank` (grabs) pose cleanly
    /// onto this skeleton regardless of bone index ordering.
    pub fn global_by_name(
        &self,
        bone: usize,
        tracks: &[(usize, Arc<EanNode>)],
        frame: f32,
        pinned: u32,
        bend: Quat,
    ) -> BoneTransform {
        self.compose(bone, bend, |i| self.local(i, tracks, frame, pinned, true))
    }

    /// `bone` in character space, from the transforms relative to the parents.
    fn compose(
        &self,
        bone: usize,
        bend: Quat,
        local: impl Fn(usize) -> BoneTransform,
    ) -> BoneTransform {
        let chest = self.slot(SLOT_CHEST);
        let bent = |i: usize| {
            let mut t = local(i);
            for (own, factor) in t.scale.iter_mut().zip(self.bones[i].scale) {
                *own *= factor;
            }
            if chest == Some(i) && bend != Quat::IDENTITY {
                t.rotation = (t.rot_quat() * bend).to_array();
            }
            t
        };
        let mut out = bent(bone);
        let mut at = self.bones[bone].parent;
        while let Some(i) = at {
            out = bent(i).compose(&out);
            at = self.bones[i].parent;
        }
        out
    }

    /// How much larger than usual the bone at the fighter's feet is.
    pub fn base_scale(&self) -> [f32; 3] {
        self.slot(SLOT_BASE)
            .map_or([1.0; 3], |bone| self.bones[bone].scale)
    }

    #[cfg(test)]
    pub(crate) fn scale_base(&mut self, scale: [f32; 3]) {
        if let Some(bone) = self.slot(SLOT_BASE) {
            self.bones[bone].scale = scale;
        }
    }

    /// Whether `bone` is `ancestor` or hangs on it.
    pub fn hangs_on(&self, bone: usize, ancestor: usize) -> bool {
        let mut at = Some(bone);
        while let Some(i) = at {
            if i == ancestor {
                return true;
            }
            at = self.bones[i].parent;
        }
        false
    }

    /// `bone` relative to its parent.
    pub(crate) fn local(
        &self,
        bone: usize,
        tracks: &[(usize, Arc<EanNode>)],
        frame: f32,
        pinned: u32,
        by_name: bool,
    ) -> BoneTransform {
        let bind = self.bones[bone].bind;
        let node = if by_name {
            let name = &self.bones[bone].name;
            tracks
                .iter()
                .find(|(_, n)| n.bone_name.eq_ignore_ascii_case(name))
                .map(|(_, n)| n)
        } else {
            tracks.iter().find(|(i, _)| *i == bone).map(|(_, n)| n)
        };
        let Some(node) = node else {
            return bind;
        };
        let mut out = bind;
        if let Some(p) = node.position.as_ref().and_then(|t| t.sample_vec4(frame)) {
            out.position = p;
            if self.slots[SLOT_BASE as usize] == Some(bone) {
                for axis in 0..3 {
                    if pinned & (1 << axis) != 0 {
                        out.position[axis] = bind.position[axis];
                    }
                }
            }
        }
        // An Euler track wins over a quaternion one (`sampleEanPose`).
        let euler = node.euler.as_ref();
        if let Some(r) = euler
            .and_then(|t| t.sample_euler_quat(frame, None))
            .or_else(|| node.rotation.as_ref()?.sample_quat(frame))
        {
            out.rotation = r;
        }
        if let Some(s) = node.scale.as_ref().and_then(|t| t.sample_vec4(frame)) {
            out.scale = s;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use toki_formats::ean::KeyframeTrack;
    use toki_formats::esk::Bone;

    fn bone(name: &str, parent: Option<usize>, pos: [f32; 3]) -> Bone {
        Bone {
            name: name.to_owned(),
            parent,
            child: None,
            sibling: None,
            relative: BoneTransform {
                position: [pos[0], pos[1], pos[2], 1.0],
                ..Default::default()
            },
            inv_bind: None,
        }
    }

    fn esk() -> Esk {
        Esk {
            bones: vec![
                bone("NULL", None, [0.0; 3]),
                bone("b_C_Base", Some(0), [0.0; 3]),
                bone("b_C_Pelvis", Some(1), [0.0, 1.0, 0.0]),
                bone("cloth", Some(2), [0.0; 3]),
                bone("b_R_Arm1", Some(2), [0.25, 0.5, 0.0]),
                bone("b_R_Hand", Some(4), [0.5, 0.0, 0.0]),
            ],
            ..Default::default()
        }
    }

    fn spin(rig: &Rig) -> Vec<(usize, Arc<EanNode>)> {
        // The arm turns a quarter about Y over 10 frames; the base walks.
        let q = Quat::from_rotation_y(core::f32::consts::FRAC_PI_2);
        let arm = EanNode {
            rotation: Some(KeyframeTrack {
                frames: vec![0, 10],
                values: vec![[0.0, 0.0, 0.0, 1.0], q.to_array()],
            }),
            ..Default::default()
        };
        let base = EanNode {
            position: Some(KeyframeTrack {
                frames: vec![0, 10],
                values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 2.0, -4.0, 1.0]],
            }),
            ..Default::default()
        };
        vec![
            (rig.bone("b_R_Arm1").unwrap(), Arc::new(arm)),
            (rig.bone("b_c_base").unwrap(), Arc::new(base)),
        ]
    }

    #[test]
    fn keeps_only_slot_bones_and_their_parents() {
        let rig = Rig::from_esk(&esk());
        assert_eq!(rig.bones.len(), 5);
        assert!(rig.bone("cloth").is_none());
        assert!(rig.slot(2).is_none(), "this skeleton has no head");
        assert!(rig.slot(999).is_none());
        for (i, b) in rig.bones.iter().enumerate() {
            assert!(b.parent.is_none_or(|p| p < i));
        }
    }

    #[test]
    fn poses_match_the_whole_skeleton() {
        let esk = esk();
        let rig = Rig::from_esk(&esk);
        let hand = rig.slot(7).unwrap();
        let at = |tracks: &[_], frame, pinned| {
            rig.global(hand, tracks, frame, pinned, Quat::IDENTITY)
                .pos_vec3()
        };
        assert_eq!(at(&[], 0.0, 0), Vec3::new(0.75, 1.5, 0.0));
        let tracks = spin(&rig);
        let close = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-5, "{a} {b}");
        close(at(&tracks, 10.0, 0), Vec3::new(0.25, 3.5, -4.5));
        // Pinned axes stay put: there the fighter itself moves.
        close(at(&tracks, 10.0, 0b100), Vec3::new(0.25, 3.5, -0.5));
        // Frames past the clip hold its last pose.
        assert_eq!(at(&tracks, 99.0, 0), at(&tracks, 10.0, 0));

        // The same pose through the renderer's path.
        let mut local: Vec<_> = esk.bones.iter().map(|b| b.relative).collect();
        local[1].position = [0.0, 1.0, -2.0, 1.0];
        let half = Quat::from_rotation_y(core::f32::consts::FRAC_PI_4);
        local[4].rotation = half.to_array();
        let whole = esk.compute_global_transforms(&local)[5].pos_vec3();
        close(at(&tracks, 5.0, 0), whole);
    }
}
