//! The recorded camera of a move, from the game's `.cam.ean` files.
//!
//! Ported from the decomp's `CameraMotion` (`src/DBXV2/Game/Battle/
//! CameraMotion.cpp`). The recording is relative to a bone of the fighter
//! and turns with the body. It follows the action's frame and ends with it.
//!
//! Not ported: the adjustments for characters and Skill bodies of unusual
//! size, demos, fog below the ground, and effects, which the game runs with
//! this camera only during lock skills.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::bac::{BacCamera, camera_flags};
use toki_formats::ean::{COMP_ROTATE, COMP_SCALE, COMP_TRANSLATE, Ean, EanClip, KeyframeTrack};

use crate::camera_effects::{BONE_HEAD, BONE_NECK, CameraTracks};
use crate::default_camera::{CameraPose, CameraStage, FREE_FOV_Y};
use crate::{BattleWorld, Fighter};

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
        let center = mob.camera_bone(playing.bone);
        let sign = if playing.turn_back { -1.0 } else { 1.0 };
        let place = |v: Vec3| {
            // Half a turn around the vertical.
            center + mob.local_to_world(v * Vec3::new(sign, 1.0, sign))
        };
        pose.position = place(pose.position);
        pose.interest = place(pose.interest);
        self.camera = pose;
        let blocked = self.stop_at_stage(world, mob, walls_end);
        let stage = Arc::clone(&self.stage);
        if self.tracks.update(&mut self.camera, world, &stage) || blocked {
            self.playing = None;
        }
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
