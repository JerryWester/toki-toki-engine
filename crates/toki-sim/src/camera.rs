use glam::{Mat4, Vec3};

use crate::math;
use crate::{BattleWorld, CameraPose, CameraSystem, Fighter, PictureSplit};

/// Local free-camera controls for one rendered frame. Never sent over the
/// network and never fed to [`crate::BattleWorld`].
#[derive(Debug, Clone, Copy, Default)]
pub struct FreeCamInput {
    /// Horizontal movement (`move_x`: right, `move_z`: forward).
    pub move_x: f32,
    pub move_z: f32,
    /// Vertical movement (`+1.0` ascend, `-1.0` descend).
    pub vertical: f32,
    /// Fast-move held (`Shift`).
    pub fast: bool,
    /// Precision slow-move held (`Alt`).
    pub slow: bool,
    /// Yaw delta in radians (positive turns right).
    pub yaw_delta: f32,
    /// Pitch delta in radians (positive looks up).
    pub pitch_delta: f32,
    /// Mouse-wheel dolly delta (positive moves forward).
    pub zoom_delta: f32,
    /// Reset back to the stage's initial viewpoint.
    pub reset: bool,
}

const MAX_PITCH_RAD: f32 = 1.553_343; // ~89 degrees
const BASE_MOVE_SPEED: f32 = 18.0;
const FAST_MOVE_SPEED: f32 = 55.0;
const SLOW_MOVE_SPEED: f32 = 4.0;

/// The split picture of a DUAL ultimate.
#[derive(Debug, Clone)]
pub struct SplitView {
    pub split: PictureSplit,
    /// Of whoever began it, on the left, and of the ally.
    pub cameras: [BattleCamera; 2],
}

/// The camera the renderer draws with. It shows either the battle camera
/// ([`crate::DefaultCamera`]) or a free-moving debug view for inspecting
/// stages and characters.
///
/// Presentation only: it lives on each machine, outside the rolled-back
/// [`crate::BattleWorld`] state.
///
/// Uses XV2's left-handed coordinate convention (`+X` right, `+Y` up, `+Z` forward).
#[derive(Debug, Clone)]
pub struct BattleCamera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_radians: f32,
    /// Turn around the view direction, in radians.
    pub roll: f32,
    /// The game takes these from the stage's `.map` (+0x80 and +0x84 of its
    /// settings, 0x140170f90): 0.1 on most stages. Close-ups of recorded
    /// cameras need the near one as small as that.
    pub near: f32,
    pub far: f32,
    /// Hides every other fighter, by index in `BattleWorld::fighters`
    /// ([`crate::camera_system::CameraSystem::alone`]).
    pub alone: Option<usize>,
    /// Hides this fighter, whose head the view is in
    /// ([`crate::camera_system::CameraSystem::inside`]).
    pub inside: Option<usize>,
    /// Shows two views side by side instead.
    pub split: Option<Box<SplitView>>,
    /// Horizontal yaw in radians (`0` = `+Z`, `+π/2` = `+X` right).
    pub yaw: f32,
    /// Vertical pitch in radians (`0` = level, positive = looking up).
    pub pitch: f32,
    /// Saved initial pose for quick reset (`R`).
    home_eye: Vec3,
    home_yaw: f32,
    home_pitch: f32,
}

impl Default for BattleCamera {
    fn default() -> Self {
        let mut cam = Self {
            eye: Vec3::new(0.0, 4.5, 13.5),
            target: Vec3::new(0.0, 1.5, 0.0),
            up: Vec3::Y,
            fov_y_radians: 50.0_f32.to_radians(),
            roll: 0.0,
            near: 0.1,
            far: 6000.0,
            alone: None,
            inside: None,
            split: None,
            yaw: 0.0,
            pitch: 0.0,
            home_eye: Vec3::new(0.0, 4.5, 13.5),
            home_yaw: 0.0,
            home_pitch: 0.0,
        };
        cam.look_at(cam.eye, cam.target);
        cam.save_home();
        cam
    }
}

impl BattleCamera {
    /// Unit 3D look direction derived from `(yaw, pitch)`.
    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = math::sin_cos(self.yaw);
        let (sp, cp) = math::sin_cos(self.pitch);
        Vec3::new(sy * cp, sp, cy * cp).normalize_or(Vec3::Z)
    }

    pub fn horizontal_forward(&self) -> Vec3 {
        let (sy, cy) = math::sin_cos(self.yaw);
        Vec3::new(sy, 0.0, cy).normalize_or(Vec3::Z)
    }

    /// Left-handed right vector (`Y × forward` = `+X` when facing `+Z`).
    pub fn horizontal_right(&self) -> Vec3 {
        Vec3::Y
            .cross(self.horizontal_forward())
            .normalize_or(Vec3::X)
    }

    /// Positions the camera at `eye` looking directly at `target`.
    pub fn look_at(&mut self, eye: Vec3, target: Vec3) {
        self.eye = eye;
        self.roll = 0.0;
        let dir = (target - eye).normalize_or(Vec3::Z);
        self.yaw = math::atan2(dir.x, dir.z);
        self.pitch = math::asin(dir.y.clamp(-1.0, 1.0)).clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD);
        self.sync_target();
    }

    /// Shows the battle camera's view.
    pub fn show(&mut self, pose: &CameraPose) {
        self.look_at(pose.position, pose.interest);
        // Keep the real distance: the shadow bias depends on it.
        self.target = pose.interest;
        self.fov_y_radians = pose.fov_y;
        self.roll = pose.roll;
    }

    /// Shows what the battle cameras do besides their view: whom they hide, and
    /// the split picture. `subject` is the one they follow.
    pub fn follow(&mut self, cameras: &CameraSystem, world: &BattleWorld, subject: usize) {
        self.alone = cameras.alone(world, subject);
        self.inside = cameras.inside(subject);
        self.split = None;
        self.split = cameras.split(world, subject).map(|(split, screens)| {
            let cameras = screens.map(|(fighter, pose, alone)| {
                let mut camera = self.clone();
                camera.show(&pose);
                camera.alone = alone.then_some(fighter);
                camera.inside = None;
                camera
            });
            Box::new(SplitView { split, cameras })
        });
    }

    fn sync_target(&mut self) {
        self.target = self.eye + self.forward();
    }

    fn save_home(&mut self) {
        self.home_eye = self.eye;
        self.home_yaw = self.yaw;
        self.home_pitch = self.pitch;
    }

    /// Resets the free camera back to the stage's initial framing pose.
    pub fn reset_to_home(&mut self) {
        self.eye = self.home_eye;
        self.roll = 0.0;
        self.yaw = self.home_yaw;
        self.pitch = self.home_pitch;
        self.sync_target();
    }

    /// Sets the initial framing behind P1 looking toward P2 / the arena, and stores it as home.
    pub fn snap_to_world(
        &mut self,
        fighters: &[Fighter],
        player_index: usize,
        lock_on_target: Option<usize>,
    ) {
        let Some(player) = fighters.get(player_index) else {
            return;
        };

        let focus = lock_on_target
            .and_then(|idx| fighters.get(idx))
            .map(|enemy| player.position.lerp(enemy.position, 0.45))
            .unwrap_or(player.position + player.facing * 5.0);

        let mut to_focus = focus - player.position;
        to_focus.y = 0.0;
        let forward = to_focus.normalize_or(Vec3::NEG_Z);
        let right = Vec3::Y.cross(forward).normalize_or(Vec3::X);

        let eye = player.position - forward * 7.5 + right * 1.1 + Vec3::Y * 2.8;
        let target = focus + Vec3::Y * 0.6;
        self.look_at(eye, target);
        self.save_home();
    }

    /// Advances the free-moving camera by one fixed tick from user input.
    pub fn apply_free_input(&mut self, input: &FreeCamInput, dt: f32) {
        if input.reset {
            self.reset_to_home();
            return;
        }

        self.yaw = (self.yaw + input.yaw_delta).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + input.pitch_delta).clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD);

        let fwd = self.forward();
        let right = self.horizontal_right();

        let speed = if input.fast {
            FAST_MOVE_SPEED
        } else if input.slow {
            SLOW_MOVE_SPEED
        } else {
            BASE_MOVE_SPEED
        };

        let mut move_dir = fwd * input.move_z + right * input.move_x + Vec3::Y * input.vertical;
        if move_dir.length_squared() > 1.0 {
            move_dir = move_dir.normalize();
        }
        self.eye += move_dir * (speed * dt);

        if input.zoom_delta.abs() > 0.0 {
            let dolly = if input.fast { 6.0 } else { 2.5 };
            self.eye += fwd * (input.zoom_delta * dolly);
        }

        self.sync_target();
    }

    /// Computes a WebGPU-compatible left-handed perspective view-projection matrix
    /// (matches XV2 `xgcore` / DirectX: `+X` right, `+Y` up, `+Z` forward, NDC Z in `[0, 1]`).
    /// World to view space (`EmCamera::calcViewMatrix`).
    pub fn view(&self) -> Mat4 {
        let view = glam::camera::lh::view::look_at_mat4(self.eye, self.target, self.up);
        let (s, c) = math::sin_cos(-self.roll);
        let roll = Mat4::from_cols_array(&[
            c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
        roll * view
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let proj = glam::camera::lh::proj::directx::perspective(
            self.fov_y_radians,
            aspect.max(0.1),
            self.near,
            self.far,
        );
        proj * self.view()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec4;

    #[test]
    fn left_handed_projection_maps_negative_x_left_when_facing_pos_z() {
        let mut cam = BattleCamera::default();
        cam.look_at(Vec3::new(0.0, 4.0, 0.0), Vec3::new(0.0, 4.0, 30.0));
        let vp = cam.view_projection(16.0 / 9.0);

        let left_clip = vp * Vec4::new(-3.6, 4.0, 30.0, 1.0);
        let right_clip = vp * Vec4::new(3.7, 4.0, 30.0, 1.0);
        assert!(
            left_clip.x / left_clip.w < 0.0,
            "x=-3.6 (beds) should project left"
        );
        assert!(
            right_clip.x / right_clip.w > 0.0,
            "x=+3.7 (table) should project right"
        );
        assert!(cam.horizontal_right().x > 0.99);
    }

    #[test]
    fn free_camera_moves_and_resets_cleanly() {
        let mut cam = BattleCamera::default();
        cam.look_at(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, 5.0, 10.0));
        cam.save_home();

        let input = FreeCamInput {
            move_z: 1.0,
            move_x: 1.0,
            vertical: 1.0,
            yaw_delta: 0.25,
            pitch_delta: -0.1,
            ..Default::default()
        };
        cam.apply_free_input(&input, 1.0);
        assert!(cam.eye.z > 0.0 && cam.eye.x > 0.0 && cam.eye.y > 5.0);

        cam.apply_free_input(
            &FreeCamInput {
                reset: true,
                ..Default::default()
            },
            1.0 / 60.0,
        );
        assert!((cam.eye - Vec3::new(0.0, 5.0, 0.0)).length() < 1e-5);
    }
}
