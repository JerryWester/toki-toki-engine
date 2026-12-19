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
            near: 0.25,
            far: 6000.0,
            yaw_offset: 0.0,
        }
    }
}

impl BattleCamera {
    fn desired_pose(
        &self,
        fighters: &[Fighter],
        player_index: usize,
        lock_on_target: Option<usize>,
    ) -> Option<(Vec3, Vec3)> {
        let player = fighters.get(player_index)?;

        let focus = lock_on_target
            .and_then(|idx| fighters.get(idx))
            .map(|enemy| player.position.lerp(enemy.position, 0.45))
            .unwrap_or(player.position + player.facing * 5.0);

        let mut to_focus = focus - player.position;
        to_focus.y = 0.0;
        let forward = to_focus.normalize_or(Vec3::NEG_Z);

        // Apply optional manual yaw orbit offset around Y (left-handed: Y × forward = +right).
        let rot = glam::Quat::from_rotation_y(self.yaw_offset);
        let dir = rot * forward;
        let right = Vec3::Y.cross(dir).normalize_or(Vec3::X);

        let desired_eye = player.position - dir * 7.5 + right * 1.1 + Vec3::Y * 2.8;
        let desired_target = focus + Vec3::Y * 0.6;
        Some((desired_eye, desired_target))
    }

    /// Smoothly tracks behind the player fighter looking toward the locked target.
    pub fn sync_to_world(
        &mut self,
        fighters: &[Fighter],
        player_index: usize,
        lock_on_target: Option<usize>,
    ) {
        let Some((desired_eye, desired_target)) =
            self.desired_pose(fighters, player_index, lock_on_target)
        else {
            return;
        };

        self.eye = self.eye.lerp(desired_eye, 0.16);
        self.target = self.target.lerp(desired_target, 0.2);
    }

    /// Immediately snaps the camera to the ideal pose behind the player.
    pub fn snap_to_world(
        &mut self,
        fighters: &[Fighter],
        player_index: usize,
        lock_on_target: Option<usize>,
    ) {
        if let Some((desired_eye, desired_target)) =
            self.desired_pose(fighters, player_index, lock_on_target)
        {
            self.eye = desired_eye;
            self.target = desired_target;
        }
    }

    pub fn horizontal_forward(&self) -> Vec3 {
        let mut f = self.target - self.eye;
        f.y = 0.0;
        f.normalize_or(Vec3::NEG_Z)
    }

    pub fn horizontal_right(&self) -> Vec3 {
        Vec3::Y.cross(self.horizontal_forward()).normalize_or(Vec3::X)
    }

    /// Computes a WebGPU-compatible left-handed perspective view-projection matrix
    /// (matches XV2 `xgcore` / DirectX: `+X` right, `+Y` up, `+Z` forward, NDC Z in `[0, 1]`).
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let view = glam::camera::lh::view::look_at_mat4(self.eye, self.target, self.up);
        let proj = glam::camera::lh::proj::directx::perspective(
            self.fov_y_radians,
            aspect.max(0.1),
            self.near,
            self.far,
        );
        proj * view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec4;

    #[test]
    fn left_handed_projection_maps_negative_x_left_when_facing_pos_z() {
        let cam = BattleCamera {
            eye: Vec3::new(0.0, 4.0, 0.0),
            target: Vec3::new(0.0, 4.0, 30.0),
            ..Default::default()
        };
        let vp = cam.view_projection(16.0 / 9.0);

        let left_clip = vp * Vec4::new(-3.6, 4.0, 30.0, 1.0);
        let right_clip = vp * Vec4::new(3.7, 4.0, 30.0, 1.0);
        assert!(left_clip.x / left_clip.w < 0.0, "x=-3.6 (beds) should project left");
        assert!(right_clip.x / right_clip.w > 0.0, "x=+3.7 (table) should project right");
        assert!(cam.horizontal_right().x > 0.99);
    }
}
