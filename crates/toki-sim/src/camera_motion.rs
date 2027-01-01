//! The recorded camera of a move, from the game's `.cam.ean` files.
//!
//! Ported from the decomp's `CameraMotion` (`src/DBXV2/Game/Battle/
//! CameraMotion.cpp`). The recording is relative to a bone of the fighter
//! and turns with the body. It follows the action's frame and ends with it.
//!
//! Not ported: demos, fog below the ground, and effects, which the game runs with
//! this camera only during lock skills.

use std::sync::Arc;

use glam::{Mat3, Vec3};
use toki_formats::bac::{BacCamera, camera_flags};
use toki_formats::ean::{COMP_ROTATE, COMP_SCALE, COMP_TRANSLATE, Ean, EanClip, KeyframeTrack};

use crate::camera_effects::{BONE_HEAD, BONE_NECK, BONE_PELVIS, CameraTracks};
use crate::default_camera::{CameraPose, CameraStage, FREE_FOV_Y};
use crate::mob_action::{is_shared_bank, slot};
use crate::{BattleWorld, Fighter, math};

/// One recorded camera.
#[derive(Debug, Clone, Default)]
pub struct CameraClip {
    pub frame_count: u32,
    /// Relative to the bone, in the body's space: `-Z` is ahead.
    pub position: KeyframeTrack,
    pub interest: KeyframeTrack,
    /// Roll and vertical field of view, in radians.
    pub roll_fov: KeyframeTrack,
}

impl CameraClip {
    fn from_ean(clip: &EanClip) -> Option<Self> {
        let node = clip.nodes.first()?;
        // The components of a camera are a position, an interest and values.
        let track = |component| {
            let found = node.value_tracks.iter().find(|(c, _)| *c == component);
            found.map(|(_, t)| t.clone()).unwrap_or_default()
        };
        let clip = Self {
            frame_count: clip.frame_count,
            position: track(COMP_TRANSLATE),
            interest: track(COMP_ROTATE),
            roll_fov: track(COMP_SCALE),
        };
        (!clip.position.values.is_empty() && !clip.interest.values.is_empty()).then_some(clip)
    }

    /// `CameraAnimator::Visit`.
    fn sample(&self, frame: f32) -> CameraPose {
        let at = |track: &KeyframeTrack| track.sample_vec3(frame).unwrap_or(Vec3::ZERO);
        let values = self.roll_fov.sample_vec4(frame);
        let [roll, fov_y, ..] = values.unwrap_or([0.0, FREE_FOV_Y.to_radians(), 0.0, 0.0]);
        CameraPose {
            position: at(&self.position),
            interest: at(&self.interest),
            fov_y,
            roll,
        }
    }
}

/// The recorded cameras of one `.cam.ean`, by [`BacCamera::ean_index`].
#[derive(Debug, Clone, Default)]
pub struct CameraBank {
    pub clips: Vec<Option<Arc<CameraClip>>>,
}

impl CameraBank {
    pub fn from_ean(ean: &Ean) -> Self {
        let clips = ean.clips.iter();
        Self {
            clips: clips
                .map(|c| CameraClip::from_ean(c.as_ref()?).map(Arc::new))
                .collect(),
        }
    }

    pub fn clip(&self, index: u16) -> Option<&Arc<CameraClip>> {
        self.clips.get(usize::from(index))?.as_ref()
    }
}

#[derive(Debug, Clone)]
struct Playing {
    clip: Arc<CameraClip>,
    /// Ends when the fighter does something else.
    action_id: i32,
    bone: u16,
    /// Frame of the action the clip starts at.
    start: f32,
    end: f32,
    clip_start: f32,
    turn_back: bool,
    fit: Fit,
}

/// How a recording is made to suit the size of the fighter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// It was made for this character.
    None,
    /// [`fitted`].
    Size,
    /// [`moved_center`].
    Center,
}

/// `CameraMotion`.
#[derive(Debug, Clone, Default)]
pub(crate) struct MotionCamera {
    pub stage: Arc<CameraStage>,
    pub tracks: CameraTracks,
    camera: CameraPose,
    /// Fighter index of the one it shows.
    subject: usize,
    playing: Option<Playing>,
}

impl MotionCamera {
    pub fn pose(&self) -> CameraPose {
        self.camera
    }

    /// Shows this place instead of the recording's, for this frame.
    pub fn move_to(&mut self, position: Vec3, interest: Vec3) {
        self.camera.position = position;
        self.camera.interest = interest;
    }

    /// `vf25`.
    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    pub fn subject(&self) -> usize {
        self.subject
    }

    /// `Start` and `Change`.
    pub fn start(
        &mut self,
        clip: &Arc<CameraClip>,
        item: &BacCamera,
        subject: usize,
        own_camera: bool,
        world: &BattleWorld,
    ) {
        let start = f32::from(item.hdr.start_time as u16);
        self.tracks.reset();
        self.subject = subject;
        self.playing = Some(Playing {
            clip: Arc::clone(clip),
            action_id: world.fighters[subject].mob_action.action_id(),
            bone: item.bone_link,
            start,
            end: start + f32::from(item.hdr.duration as u16),
            clip_start: f32::from(item.start_frame),
            turn_back: item.flags & camera_flags::TURN_BACK != 0,
            fit: match own_camera {
                _ if item.flags & camera_flags::MOVE_ONLY != 0 => Fit::Center,
                true => Fit::None,
                false => Fit::Size,
            },
        });
    }

    pub fn stop(&mut self) {
        self.tracks.reset();
        self.playing = None;
    }

    /// `vf02`: one frame. Returns whether there is a new view. `walls_end`:
    /// a wall that is much in the way ends the camera.
    pub fn update(&mut self, world: &BattleWorld, walls_end: bool) -> bool {
        let Some(playing) = &self.playing else {
            return false;
        };
        let Some(mob) = world.fighters.get(self.subject) else {
            self.stop();
            return false;
        };
        let time = mob.mob_action.raw_frame() as f32 / 65536.0;
        if mob.mob_action.action_id() != playing.action_id || time > playing.end {
            self.stop();
            return false;
        }
        let last = playing.clip.frame_count.saturating_sub(1) as f32;
        let frame = playing.clip_start + time - playing.start;
        let mut pose = playing.clip.sample(frame.clamp(0.0, last));
        match playing.fit {
            Fit::None => {}
            Fit::Size => {
                (pose.position, pose.interest) =
                    fitted(mob, playing.bone, pose.position, pose.interest);
            }
            Fit::Center => {}
        }
        let body = mob.camera_axes();
        let mut center = turned_center(mob, playing.bone, body);
        if playing.fit == Fit::Center {
            center = moved_center(mob, playing.bone, center);
        }
        let sign = if playing.turn_back { -1.0 } else { 1.0 };
        let place = |v: Vec3| {
            // Half a turn around the body's own vertical.
            center + body * (v * Vec3::new(sign, 1.0, sign))
        };
        pose.position = place(pose.position);
        pose.interest = place(pose.interest);
        self.camera = pose;
        let blocked = self.stop_at_stage(world, mob, walls_end);
        let stage = Arc::clone(&self.stage);
        if self.tracks.update(&mut self.camera, world, &stage) || blocked {
            self.playing = None;
        }
        self.camera.roll += tilt(&self.camera, body * Vec3::Y);
        true
    }

    /// `StopAtStage`. Returns whether the camera has to end.
    fn stop_at_stage(&mut self, world: &BattleWorld, mob: &Fighter, walls_end: bool) -> bool {
        let radius = self.stage.wall_distance;
        let mut center = mob.camera_bone(BONE_NECK);
        if !mob.airborne && center.y - mob.floor <= radius {
            center.y = mob.floor + radius + 0.01;
        }
        let before = self.camera.position;
        let Some(hit) = self.stage.cast(&world.terrain, center, before) else {
            return false;
        };
        let stop = hit.center;
        // The usual cut-off distance (`m_wallDistance3e4`).
        if walls_end
            && (before.distance(stop) > 3.0
                || is_near(mob, stop)
                || center.distance(stop) < mob.body.radius * 1.5)
        {
            return true;
        }
        let way = (center - stop).normalize_or_zero() * 0.2;
        self.camera.interest += way;
        self.camera.position = stop + way;
        false
    }
}

impl Fighter {
    /// The body's axes for a recorded camera: yaw, pitch and lean
    /// (`sub_140096150`).
    pub(crate) fn camera_axes(&self) -> Mat3 {
        self.orientation() * Mat3::from_quat(math::axis_angle(Vec3::Z, self.lean))
    }
}

/// Where the bone is that a recording is relative to. The part of `vf02` that
/// turns it around the pelvis with the pitch, because the ground bone of most
/// recordings does not hang on that.
fn turned_center(mob: &Fighter, bone: u16, body: Mat3) -> Vec3 {
    let center = mob.camera_bone(bone);
    if mob.pitch.abs() <= 0.001 {
        return center;
    }
    let pelvis = mob.camera_bone(BONE_PELVIS);
    pelvis + math::axis_angle(body * Vec3::X, mob.pitch) * (center - pelvis)
}

/// The roll of a camera whose up is this way instead of the world's.
pub(crate) fn tilt(camera: &CameraPose, up: Vec3) -> f32 {
    let ahead = camera.interest - camera.position;
    let Some(right) = Vec3::Y.cross(ahead).try_normalize() else {
        return 0.0;
    };
    let above = ahead.cross(right).normalize_or(Vec3::Y);
    -math::atan2(up.dot(right), up.dot(above))
}

/// Body slot of the node `g_x_CAM`.
const SLOT_CAMERA: u16 = 23;

/// The scale of a bone in the playing clip, which has the build of a created
/// character.
fn bone_scale(mob: &Fighter, slot: u16) -> Vec3 {
    let bone = mob.mob_action.slot_transform(slot);
    bone.map_or(Vec3::ONE, |t| t.scale_vec3())
}

/// The part of `vf02` that suits a recording to the fighter. Most were made
/// for a body of Goku's size.
fn fitted(mob: &Fighter, bone: u16, position: Vec3, interest: Vec3) -> (Vec3, Vec3) {
    let action = &mob.mob_action;
    let bac = action.bac();
    let bank = action.current_clip().map_or(0, |(bank, ..)| bank);
    let shared = is_shared_bank(bank);
    let created = bac.created.is_some();
    let mut scale = bone_scale(mob, bone);
    let mut height = mob.view_height;
    let mut interest_rate = 1.0;
    // The factors of the odd shapes are the game's, apparently chosen by eye.
    let both = mob.reach + mob.view_height;
    // Clips of the character's own fit its height already.
    let own_height = |scale: &mut Vec3, height: &mut f32| {
        (scale.x, scale.z) = (2.0 - *height, 2.0 - *height);
        *height = 1.0;
    };
    let in_common = || {
        let special = action.action_id() == bac.base_ids[slot::CHARA] + 0x1d6;
        let special = special || action.current_bac_slot() == Some(3);
        if special { 0.7 } else { 0.403 }
    };
    match bac.chara_code.as_str() {
        "BUL" => {
            height = both
                * match bank {
                    0 => in_common(),
                    2 => 0.53,
                    _ => 0.5,
                };
        }
        "BUZ" | "MAM" => match bank {
            0 => height = both * in_common(),
            2 => {
                let rate = match action.action_id() {
                    0x72bb | 0x72bc if created => {
                        let low = if scale.y > 0.5 { 0.78 } else { 0.88 };
                        scale = Vec3::new(1.0, scale.y * low, 1.0);
                        interest_rate = 0.97;
                        0.678
                    }
                    0x72b9 | 0x72ba | 0x72d2 if created => 0.6,
                    _ => 0.403,
                };
                height = both * rate;
            }
            5..=8 => own_height(&mut scale, &mut height),
            _ => {}
        },
        _ if created => {
            if !shared {
                own_height(&mut scale, &mut height);
            }
        }
        _ if !shared => return (position, interest),
        "GRD" if bank == 0 => height = both * 0.43,
        "BRL" | "TM1" if bank == 0 => height = both * 0.45,
        _ => {}
    }

    // With the way the clip moves the body, which the recording goes along with.
    let base = action.slot_in_clip(SLOT_CAMERA);
    let base = base.map_or(Vec3::ZERO, |t| t.pos_vec3() * scale);
    let raise = mob.raise();
    let fit = |v: Vec3| {
        let v = v * scale;
        v.with_y((v.y - base.y) * height + base.y - raise)
    };
    let mut fitted = (fit(position), fit(interest));
    fitted.1.y *= interest_rate;
    if height > 1.0 {
        // Further away from a large body.
        let way = (position - interest).normalize_or_zero();
        let way = way * position.distance(base) * (height - 1.0);
        fitted.0 += way;
        fitted.1 += way;
    }
    fitted
}

/// The end of `vf02`: the bone that a recording with
/// [`camera_flags::MOVE_ONLY`] is relative to, for a created character. The
/// game multiplies the height above the origin of the stage, which only works
/// on a floor at 0; here it is the height above the feet.
fn moved_center(mob: &Fighter, bone: u16, center: Vec3) -> Vec3 {
    let bac = mob.mob_action.bac();
    if bac.created.is_none() && bac.chara_code != "BUZ" {
        return center;
    }
    let scale = bone_scale(mob, bone).y;
    let rate = if scale > 1.0 {
        1.0 - scale
    } else {
        scale * 0.5
    };
    let feet = mob.feet().y;
    center.with_y(feet + (center.y - feet) * rate)
}

/// `IsNearSubject`: whether a point is in front of the fighter's head.
fn is_near(mob: &Fighter, point: Vec3) -> bool {
    const HEIGHTS: [f32; 5] = [0.4, 0.5, 0.8, 0.9, 1.2];
    const RADII: [f32; 5] = [0.3, 0.3, 0.4, 0.4, 0.7];
    let (Some(height), Some(radius)) = (HEIGHTS.get(mob.size_class), RADII.get(mob.size_class))
    else {
        return false;
    };
    let way = point - mob.camera_bone(BONE_HEAD);
    let along = way.dot(mob.camera_bone_up(BONE_HEAD) * *height);
    // The mixed units are the game's.
    (0.0..=radius * radius).contains(&along) && way.length_squared() - along * along <= *radius
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mob_action::BacSet;

    const POSITION: Vec3 = Vec3::new(0.5, 1.2, -3.0);
    const INTEREST: Vec3 = Vec3::new(0.0, 1.0, 0.0);

    /// A fighter of this code and size, who plays a clip of `bank`.
    fn fighter(code: &str, created: Option<i32>, size: f32, bank: i16) -> Fighter {
        let mut bac = crate::scenario::demo_bac();
        let toki_formats::bac::BacTypeItems::Animation(anims) = &mut bac.entries[20].types[0]
        else {
            unreachable!()
        };
        anims[0].ean_type = bank;
        let mut f = BattleWorld::new_training_arena().fighters.remove(0);
        f.set_bac(Arc::new(BacSet {
            chara_code: code.to_owned(),
            created,
            ..BacSet::with_chara(bac)
        }));
        (f.view_height, f.reach) = (size, size);
        assert!(f.mob_action.start_action(20));
        f
    }

    fn close(a: (Vec3, Vec3), b: (Vec3, Vec3)) {
        assert!(
            a.0.distance(b.0) < 1e-5 && a.1.distance(b.1) < 1e-5,
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn recordings_fit_the_height_of_the_body() {
        let fit = |f: &Fighter| fitted(f, 24, POSITION, INTEREST);
        // Goku's size is what they were made for.
        close(fit(&fighter("GOK", None, 1.0, 0)), (POSITION, INTEREST));
        // Lower down for a small body, higher and further off for a tall one.
        let at = |y: f32| Vec3::new(1.0, y, 1.0);
        for (code, created) in [("KLL", None), ("HUF", Some(101))] {
            let small = fighter(code, created, 0.7, 12);
            close(fit(&small), (POSITION * at(0.7), INTEREST * at(0.7)));
        }
        let back = (POSITION - INTEREST).normalize() * POSITION.length() * 0.2;
        let tall = (POSITION * at(1.2) + back, INTEREST * at(1.2) + back);
        close(fit(&fighter("PIC", None, 1.2, 12)), tall);
    }

    #[test]
    fn recordings_go_along_with_a_clip_that_lifts_the_body() {
        use toki_formats::ean::EanNode;
        use toki_formats::esk::{Bone, BoneTransform, Esk};
        let bone = |name: &str, parent| Bone {
            name: name.to_owned(),
            parent,
            child: None,
            sibling: None,
            relative: BoneTransform::default(),
            inv_bind: None,
        };
        let bones = vec![bone("b_C_Base", None), bone("g_x_CAM", Some(0))];
        let rig = crate::pose::Rig::from_esk(&Esk {
            bones,
            ..Esk::default()
        });
        let lift = EanNode {
            position: Some(KeyframeTrack {
                frames: vec![0],
                values: vec![[0.0, 6.0, 0.0, 1.0]],
            }),
            ..EanNode::default()
        };
        let clip = crate::mob_action::ClipMotion {
            frame_count: 30,
            bones: vec![(rig.bone("b_C_Base").unwrap(), Arc::new(lift))],
            ..Default::default()
        };
        let mut f = fighter("KLL", None, 0.7, 0);
        let mut bac = f.mob_action.bac().as_ref().clone();
        bac.rig = Some(rig);
        bac.cmn_anims = Some(crate::mob_action::AnimBank {
            clips: vec![Some(clip); 64],
        });
        f.set_bac(Arc::new(bac));
        assert!(f.mob_action.start_action(20));
        // A metre above the body of Goku's size, and 0.7 m above this one.
        let at = |y: f32| Vec3::new(0.0, y, -3.0);
        let (position, interest) = fitted(&f, 24, at(7.0), at(6.0));
        let raise = f.raise();
        close((position, interest), (at(6.7 - raise), at(6.0 - raise)));
    }

    #[test]
    fn recordings_for_the_characters_own_clips_keep_their_height() {
        let fit = |f: &Fighter| fitted(f, 24, POSITION, INTEREST);
        close(fit(&fighter("KLL", None, 0.7, 5)), (POSITION, INTEREST));
        let wide = Vec3::new(1.3, 1.0, 1.3);
        let created = fighter("HUF", Some(101), 0.7, 5);
        close(fit(&created), (POSITION * wide, INTEREST * wide));
    }

    #[test]
    fn odd_shapes_have_factors_of_their_own() {
        let height = |code, created, bank| {
            let f = fighter(code, created, 0.6, bank);
            fitted(&f, 24, POSITION, INTEREST).1.y
        };
        for (code, created, bank, want) in [
            ("GRD", None, 0, 1.2 * 0.43),
            ("GRD", None, 12, 0.6),
            ("BRL", None, 0, 1.2 * 0.45),
            ("BUL", None, 0, 1.2 * 0.403),
            ("BUL", None, 12, 1.2 * 0.5),
            ("MAM", Some(106), 2, 1.2 * 0.403),
            ("MAM", Some(106), 12, 0.6),
        ] {
            let got = height(code, created, bank);
            assert!((got - want).abs() < 1e-5, "{code} {bank}: {got} {want}");
        }
    }

    #[test]
    fn recordings_tilt_with_the_body() {
        // The camera of a recording 3 m to the side, for a fighter who aims up.
        let still = |v: [f32; 4]| KeyframeTrack {
            frames: vec![0],
            values: vec![v],
        };
        let clip = Arc::new(CameraClip {
            frame_count: 1,
            position: still([3.0, 1.0, 0.0, 1.0]),
            interest: still([0.0, 1.0, 0.0, 1.0]),
            roll_fov: still([0.0, 0.8, 0.0, 0.0]),
        });
        let view = |pitch: f32| {
            let mut w = BattleWorld::new_training_arena();
            let mut f = fighter("GOK", None, 1.0, 0);
            (f.pitch, f.airborne) = (pitch, true);
            f.position.y = 30.0;
            w.fighters[0] = f;
            let mut item = crate::camera_effects::tests::item(3);
            item.hdr.duration = 30;
            item.bone_link = 24;
            let mut c = MotionCamera::default();
            c.start(&clip, &item, 0, false, &w);
            assert!(c.update(&w, false));
            let mut shown = crate::BattleCamera::default();
            shown.show(&c.pose());
            let f = &w.fighters[0];
            (
                c.pose(),
                shown.view().transform_vector3(f.forward()),
                f.clone(),
            )
        };
        let (level, ahead_level, _) = view(0.0);
        assert!(level.roll.abs() < 1e-5);
        for pitch in [0.7, -0.7] {
            let (pose, ahead, f) = view(pitch);
            // It stays beside the body and the way ahead looks the same.
            assert!(ahead.distance(ahead_level) < 1e-4, "{ahead} {ahead_level}");
            assert!((pose.roll.abs() - 0.7).abs() < 1e-4, "{}", pose.roll);
            let pelvis = f.camera_bone(BONE_PELVIS);
            let up = f.body_to_world(Vec3::Y);
            let height = (pose.interest - pelvis).dot(up);
            assert!(height.abs() < 1e-4, "{height}");
        }
    }

    #[test]
    fn a_camera_that_only_moves_follows_half_the_height_of_a_created_character() {
        let feet = |f: &Fighter| f.feet();
        let created = fighter("HUF", Some(101), 0.7, 12);
        let center = feet(&created) + Vec3::new(1.0, 0.4, 0.0);
        let moved = moved_center(&created, 24, center);
        assert!(moved.distance(feet(&created) + Vec3::new(1.0, 0.2, 0.0)) < 1e-5);
        let cast = fighter("KLL", None, 0.7, 12);
        assert_eq!(moved_center(&cast, 24, center), center);
    }
}
