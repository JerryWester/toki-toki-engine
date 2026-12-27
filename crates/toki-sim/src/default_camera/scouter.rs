//! The view through the scouter (the decomp's `CameraScouter`,
//! `src/DBXV2/Game/Battle/CameraScouter.cpp`).
//!
//! It sits in the fighter's head and turns to the lock-on target. Without a
//! target the stick and the mouse turn it.
//!
//! Left out: the other things a fighter can look at (gates, items), and the
//! change of fog and shadows below the ground.

use super::*;
use crate::camera_effects::BONE_HEAD;

const FOV_Y: f32 = 30.0;
/// Degrees per frame with the stick all the way.
const TURN_RATE: f32 = 4.0;
/// The view stays this many degrees away from straight up and down.
const PITCH_LIMIT: f32 = 30.0;
/// The most the point it looks at moves per frame.
const FOLLOW_STEP: f32 = 2.0;
/// The point it looks at is at least this far away, seen from above.
const MIN_DISTANCE: f32 = 1.6;
/// Without a target it looks at a point this far away.
const FREE_DISTANCE: f32 = 11.0;

/// `CameraScouter`.
#[derive(Debug, Clone, Default)]
pub struct ScouterCamera {
    /// Scales the stick and mouse; negative inverts.
    pub stick_rate: (f32, f32),
    camera: CameraPose,
    direction: Vec3,
    /// Fighter index of the target of the last frame (`m_target3a8`).
    target: Option<usize>,
}

impl ScouterCamera {
    pub fn new(stick_rate: (f32, f32)) -> Self {
        Self {
            stick_rate,
            ..Self::default()
        }
    }

    pub fn pose(&self) -> CameraPose {
        self.camera
    }

    /// `vf22`: takes over from another camera's view.
    pub(crate) fn look_from(&mut self, view: &CameraPose) {
        self.camera = CameraPose {
            fov_y: FOV_Y.to_radians(),
            roll: 0.0,
            ..*view
        };
        self.direction = (view.interest - view.position).normalize_or(Vec3::Z);
    }

    /// `vf02`: one 60 Hz frame.
    pub fn update(&mut self, world: &BattleWorld, stick: &CameraStick) {
        let Some(player) = world.fighters.get(world.player_index) else {
            return;
        };
        self.camera.position = player.camera_bone(BONE_HEAD);
        let last = self.target;
        let target = subjects(world).and_then(|(_, target)| target);
        self.target = target.map(|(index, _)| index);
        match target {
            Some((_, subject)) => {
                if last.is_none() {
                    self.camera.interest = subject.center;
                }
                self.follow(subject.center);
            }
            None => self.turn(stick),
        }
    }

    /// `FollowTarget`.
    fn follow(&mut self, target: Vec3) {
        let eye = self.camera.position;
        let way = target - self.camera.interest;
        let mut interest = self.camera.interest + way.clamp_length_max(FOLLOW_STEP);
        let level = flat(interest - eye);
        if level.length_squared() <= MIN_DISTANCE * MIN_DISTANCE {
            let level = level.normalize_or_zero() * MIN_DISTANCE;
            interest = Vec3::new(eye.x + level.x, interest.y, eye.z + level.z);
        }
        self.camera.interest = interest;
        self.direction = (interest - eye).normalize_or(self.direction);
    }

    /// `UpdateFreeLook` and `LimitPitch`.
    fn turn(&mut self, input: &CameraStick) {
        let yaw = (input.stick.0 + input.mouse.0 * 0.1) * self.stick_rate.0 * TURN_RATE;
        let pitch = (input.stick.1 - input.mouse.1 * 0.1) * self.stick_rate.1 * TURN_RATE;
        // From straight up.
        let angle = math::acos(self.direction.y.clamp(-1.0, 1.0));
        let limit = PITCH_LIMIT.to_radians();
        let goal = (angle - pitch.to_radians()).clamp(limit, std::f32::consts::PI - limit);
        let side = Vec3::Y.cross(self.direction).normalize_or(Vec3::X);
        let turn = rotation(Vec3::Y, yaw.to_radians()) * rotation(side, goal - angle);
        self.direction = (turn * self.direction).normalize_or(self.direction);
        self.camera.interest = self.camera.position + self.direction * FREE_DISTANCE;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{place, world};
    use super::*;

    fn started(w: &BattleWorld) -> ScouterCamera {
        let mut c = ScouterCamera::new((1.0, 1.0));
        c.look_from(&CameraPose {
            position: Vec3::new(0.0, 3.0, -8.0),
            interest: Vec3::new(0.0, 1.0, 0.0),
            fov_y: 0.8,
            roll: 0.1,
        });
        c.update(w, &CameraStick::default());
        c
    }

    #[test]
    fn looks_from_the_head_at_the_target() {
        let mut w = world();
        place(&mut w, Vec3::ZERO, Vec3::new(0.0, 0.0, 10.0));
        let mut c = started(&w);
        let pose = c.pose();
        assert_eq!(pose.position, w.fighters[0].camera_bone(BONE_HEAD));
        let center = Subject::of(&w.fighters[1]).center;
        assert!(pose.interest.distance(center) < 1e-4);
        assert!((pose.fov_y.to_degrees() - 30.0).abs() < 1e-3 && pose.roll == 0.0);
        // It needs a moment to turn to a target that jumps away.
        place(&mut w, Vec3::ZERO, Vec3::new(5.0, 0.0, 10.0));
        c.update(&w, &CameraStick::default());
        assert!((c.pose().interest.distance(center) - 2.0).abs() < 1e-3);
    }

    #[test]
    fn a_target_overhead_does_not_flip_the_view() {
        let mut w = world();
        place(&mut w, Vec3::ZERO, Vec3::new(0.0, 6.0, 0.5));
        let c = started(&w);
        let level = flat(c.pose().interest - c.pose().position);
        assert!((level.length() - MIN_DISTANCE).abs() < 1e-3, "{level}");
        assert!(level.z > 0.0);
    }

    #[test]
    fn the_stick_turns_it_without_a_target() {
        let mut w = world();
        w.fighters[0].lock_on = None;
        let mut c = started(&w);
        let look = |c: &ScouterCamera| (c.pose().interest - c.pose().position).normalize();
        let mut run = |stick, frames| {
            let input = CameraStick {
                stick,
                ..CameraStick::default()
            };
            for _ in 0..frames {
                c.update(&w, &input);
            }
            look(&c)
        };
        let ahead = run((0.0, 0.0), 1);
        assert!(ahead.z > 0.9);
        // 22 frames of 4 degrees to the right, which is +X when looking to +Z.
        let right = run((1.0, 0.0), 22);
        assert!(right.x > 0.9, "{right}");
        let up = run((0.0, 1.0), 60);
        assert!(
            (up.y - crate::math::cos(30f32.to_radians())).abs() < 1e-3,
            "{up}"
        );
        let down = run((0.0, -1.0), 60);
        assert!(
            (down.y + crate::math::cos(30f32.to_radians())).abs() < 1e-3,
            "{down}"
        );
        assert!(down.x > 0.4);
    }
}
