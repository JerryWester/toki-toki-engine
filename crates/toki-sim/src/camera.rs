use glam::{Mat4, Vec3};

use crate::Fighter;

/// Third-person lock-on battle camera.
#[derive(Debug, Clone)]
pub struct BattleCamera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_radians: f32,
    pub near: f32,
    pub far: f32,
    pub yaw_offset: f32,
}

impl Default for BattleCamera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 4.5, 13.5),
            target: Vec3::new(0.0, 1.5, 0.0),
            up: Vec3::Y,
            fov_y_radians: 50.0_f32.to_radians(),
            near: 0.1,
            far: 400.0,
            yaw_offset: 0.0,
        }
    }
}

impl BattleCamera {
    /// Positions the camera behind the player fighter looking toward the locked target.
    pub fn sync_to_world(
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

        // Apply optional manual yaw orbit offset around Y.
        let rot = glam::Quat::from_rotation_y(self.yaw_offset);
        let dir = rot * forward;
        let right = dir.cross(Vec3::Y).normalize_or(Vec3::X);

        let desired_eye = player.position - dir * 7.5 + right * 1.1 + Vec3::Y * 2.8;
        let desired_target = focus + Vec3::Y * 0.6;

        self.eye = self.eye.lerp(desired_eye, 0.16);
        self.target = self.target.lerp(desired_target, 0.2);
    }

    pub fn horizontal_forward(&self) -> Vec3 {
        let mut f = self.target - self.eye;
        f.y = 0.0;
        f.normalize_or(Vec3::NEG_Z)
    }

    pub fn horizontal_right(&self) -> Vec3 {
        self.horizontal_forward().cross(Vec3::Y).normalize_or(Vec3::X)
    }

    /// Computes a WebGPU-compatible perspective view-projection matrix (NDC Z in `[0, 1]`, Y-up).
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let view = glam::camera::rh::view::look_at_mat4(self.eye, self.target, self.up);
        let proj = glam::camera::rh::proj::directx::perspective(
            self.fov_y_radians,
            aspect.max(0.1),
            self.near,
            self.far,
        );
        proj * view
    }
}
