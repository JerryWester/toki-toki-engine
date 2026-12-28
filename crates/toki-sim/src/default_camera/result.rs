//! The view of the winner, or of the beaten player, after a fight: the camera
//! effects 29 and 30 (`CameraBase::vf45` and `vf46`).

use glam::Vec3;

use super::{CameraPose, DefaultCamera, FREE_FOV_Y};
use crate::camera_effects::{BONE_GROUND, BONE_HEAD, BONE_PELVIS};
use crate::demo::Verdict;
use crate::{BattleWorld, Fighter};

/// The body moves this far before the camera does (`Approach`).
const SLACK: f32 = 0.12;
/// The share of the way it follows per frame, unless it is farther off than 1.
const FOLLOW: f32 = 0.05;

/// `Approach`, then the slow way there.
fn follow(from: Vec3, to: Vec3) -> Vec3 {
    let way = to - from;
    let length = (way.length() - SLACK).max(0.0);
    let rate = if length > 1.0 { 1.0 } else { FOLLOW };
    from + way.normalize_or_zero() * length * rate
}

impl DefaultCamera {
    /// The last look at the player's own fighter where the fight left them.
    ///
    /// The view starts from there, since the bones have yet to follow when the
    /// game puts the fighters back. So it stays [`SLACK`] short of its place,
    /// on the side they came from.
    pub(crate) fn leave_fight(&mut self, world: &BattleWorld) {
        self.left_at = self.result_view(world);
    }

    /// Looks at the player's own fighter from now on, until it is reset.
    pub(crate) fn show_result(&mut self, world: &BattleWorld) {
        let left_at = self.left_at.take();
        self.reset(world);
        self.result = left_at.or_else(|| self.result_view(world));
        self.follow_result(world);
    }

    /// One frame of that. Says whether it is on.
    pub(super) fn follow_result(&mut self, world: &BattleWorld) -> bool {
        let (Some(last), Some(next)) = (self.result, self.result_view(world)) else {
            return false;
        };
        self.result = Some((follow(last.0, next.0), follow(last.1, next.1)));
        self.update_result();
        true
    }

    fn update_result(&mut self) {
        if let Some((position, interest)) = self.result {
            self.camera = CameraPose {
                position,
                interest,
                fov_y: FREE_FOV_Y.to_radians(),
                roll: 0.0,
            };
            self.previous = self.camera;
        }
    }

    /// Where the camera goes and what it looks at.
    fn result_view(&self, world: &BattleWorld) -> Option<(Vec3, Vec3)> {
        let mob: &Fighter = world.fighters.get(world.player_index)?;
        let has_won = world.demo.as_ref()?.verdict(mob.team) == Verdict::Won;
        // `GetSkillStep`: by the action, which is one of two here.
        let view = self.params.usual.close[usize::from(!has_won)];
        let bone = mob.camera_bone(match view.bone {
            -1 | 1 => BONE_PELVIS,
            2 => BONE_GROUND,
            _ => BONE_HEAD,
        });
        let mut position = bone + mob.local_to_world(view.position.into());
        if let Some(hit) = self.stage.cast(&world.terrain, bone, position) {
            position = hit.center;
        }
        Some((position, bone + mob.local_to_world(view.interest.into())))
    }
}
