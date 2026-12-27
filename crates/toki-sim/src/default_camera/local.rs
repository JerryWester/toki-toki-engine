//! The camera of two players on one screen (the decomp's `CameraLocal`,
//! `src/DBXV2/Game/Battle/CameraLocal.cpp`).
//!
//! The game uses it for local battles without a split screen. It frames both
//! fighters like [`DefaultCamera`], but takes no input, ignores the lock-on
//! and can change to the other fighter's side during a throw.
//!
//! Left out because the engine has no such states yet: the change of side
//! when only one fighter is in a hit reaction (states 14, 15, 19-21 and
//! later ones) and the records for giant transformations. The game never
//! sets `kSwapIfBlocked`, `kFollowState32` and `kWatchState32` by default.

use super::*;

/// `CameraLocal`.
#[derive(Debug, Clone)]
pub struct LocalCamera {
    common: DefaultCamera,
    /// Fighter index of the one the camera is behind (`m_subject3a0`).
    subject: usize,
}

impl LocalCamera {
    pub fn new(params: CameraParams) -> Self {
        Self {
            common: DefaultCamera::new(params),
            subject: 0,
        }
    }

    /// Takes the first player's framing values and the stage's walls. As in
    /// the game, the values stay when the camera changes sides.
    pub fn set_stage(&mut self, params: CameraParams, stage: Arc<CameraStage>) {
        self.common.params = params;
        self.common.stage = stage;
    }

    pub fn pose(&self) -> CameraPose {
        self.common.pose()
    }

    pub(crate) fn set_blending(&mut self, blending: bool) {
        self.common.set_blending(blending);
    }

    /// `vf22`: takes over from another camera's view.
    pub(crate) fn look_from(&mut self, view: &CameraPose) {
        let c = &mut self.common;
        c.camera.position = view.position;
        c.camera.interest = view.interest;
        c.direction = flat(view.interest - view.position).normalize_or(c.direction);
    }

    /// Starts behind the first player at once.
    pub fn reset(&mut self, world: &BattleWorld) {
        self.subject = world.player_index;
        let Some((subject, target)) = self.subjects(world) else {
            return;
        };
        let c = &mut self.common;
        *c = DefaultCamera {
            stage: Arc::clone(&c.stage),
            size: target.1.size,
            ..DefaultCamera::new(c.params)
        };
        let dir = (target.1.center - subject.center).normalize_or(Vec3::Z);
        c.camera.position = subject.center;
        c.camera.interest = subject.center + dir * 10.0;
        c.position = subject.center;
        c.target = target.1.center;
        // Locked on from the start, or the first update would begin anew.
        c.locked = Some(target.0);
        c.direction = dir;
        c.update_blends();
        // To one side of the line, like `DefaultCamera::reset`.
        c.angle = c.angle_limit_at(c.distance_blend) * 0.5;
        c.snap_direction = true;
        c.update_local_position(&subject, &target);
        c.shown = c.camera;
        c.keep_above_ground(&subject, 0.05, 0.05);
        c.turn_out_of_walls(&world.terrain);
        c.stop_in_front_of_wall(&world.terrain);
        c.camera.fov_y = c.fov_y();
        c.previous = c.camera;
        c.position_rate = 0.5;
        c.interest_rate = 0.5;
    }

    /// `vf02`: one 60 Hz frame.
    pub fn update(&mut self, world: &BattleWorld) {
        let Some((_, target)) = self.subjects(world) else {
            return;
        };
        self.common.camera.position = self.common.shown.position;
        self.common.camera.interest = self.common.shown.interest;
        self.common.update_blends();
        if self.common.should_swap(&target.1) {
            self.subject = target.0;
        }
        let Some((subject, target)) = self.subjects(world) else {
            return;
        };
        let c = &mut self.common;
        c.update_local_position(&subject, &target);
        c.shown = c.camera;
        c.update_hover(subject.airborne, 0.06);
        c.keep_above_ground(&subject, 0.05, 0.05);
        c.turn_out_of_walls(&world.terrain);
        c.stop_in_front_of_wall(&world.terrain);
        // Unlike `DefaultCamera`, it also glides to where walls put it.
        c.follow();
        // The camera must not be at the point it looks at.
        if (c.camera.position - c.camera.interest).abs().max_element() <= SAME_POINT {
            c.camera.position += Vec3::X;
        }
    }

    /// The fighter the camera is behind and the opponent.
    fn subjects(&self, world: &BattleWorld) -> Option<(Subject, (usize, Subject))> {
        let subject = world.fighters.get(self.subject)?;
        let i = world.fighters.iter().position(|f| f.team != subject.team)?;
        Some((Subject::of(subject), (i, Subject::of(&world.fighters[i]))))
    }
}

/// The functions that differ from `CameraDefault`'s.
impl DefaultCamera {
    /// `UpdateSwap`: during the target's throw, looks from the side of the
    /// fighter who is nearer to the camera.
    fn should_swap(&self, target: &Subject) -> bool {
        let eye = self.shown.position;
        target.throwing && self.position.distance_squared(eye) > self.target.distance_squared(eye)
    }

    /// `UpdatePosition`.
    fn update_local_position(&mut self, subject: &Subject, target: &(usize, Subject)) {
        let (index, target) = target;
        self.size = target.size;
        self.update_target(subject, Some(*index));
        self.last_position = self.position;
        self.last_target = self.target;
        self.position = subject.center;
        self.target = if self.size == GIANT {
            target.giant_center
        } else {
            target.center
        };
        lower_target(self.position.y, &mut self.target.y);
        self.update_local_angle(subject, target);
        self.update_local_direction();
        self.place_camera(true, |c| c.limit_pitch(c.target.y - c.position.y, 0.1));
    }

    /// `UpdateAngle`.
    fn update_local_angle(&mut self, subject: &Subject, target: &Subject) {
        let way = self.target - self.position;
        let last_way = self.last_target - self.last_position;
        let moved = self.target.distance_squared(self.last_target);
        let edge = self.angle_limit_at(self.distance_blend);
        self.angle_limit = edge;
        let near = self.is_target_near();
        let limit = if near { std::f32::consts::PI } else { edge };
        let throwing = subject.throwing || target.throwing;

        let view = self.camera.interest - self.camera.position;
        let right = Vec3::Y.cross(view).normalize_or(Vec3::X);
        if right.dot(last_way) * right.dot(way) < 0.0 && moved < 25.0 {
            // They changed sides on the screen.
            if near && (subject.jumping || target.jumping || throwing) {
                if self.angle != 0.0 {
                    let sign = if self.angle < 0.0 { 1.0 } else { -1.0 };
                    self.angle = (std::f32::consts::PI - self.angle.abs()) * sign;
                }
            } else {
                self.angle = -self.angle;
            }
        }
        if self.angle == 0.0 {
            // Start on the side the camera is.
            let to_target = (self.target - self.camera.position).normalize_or_zero();
            let left = to_target.cross(Vec3::Y);
            self.angle = left.dot(way.normalize_or_zero()) * 0.0001;
        }
        // How far the line turned. `GetEulerAngles` gives at most a quarter
        // turn: nothing when the camera has just changed sides.
        let now = flat(way).normalize_or_zero();
        let last = flat(last_way).normalize_or_zero();
        let mut change = math::asin(now.cross(last).y.clamp(-1.0, 1.0));
        if self.angle.abs() < edge * 0.2 {
            // Move out of the middle.
            change += if self.angle > 0.0 { 0.01 } else { -0.01 } * edge;
        }
        if subject.attacking {
            let sign = if self.angle < 0.0 { -1.0 } else { 1.0 };
            self.turn = self.turn_rate() * sign;
        }
        if throwing {
            self.turn = 0.0;
        }
        let mut next = self.turn + change + self.angle;
        if self.turn < 0.0 && !(-edge..=0.0).contains(&next) {
            next = -edge;
            self.turn = 0.0;
        } else if self.turn > 0.0 && !(0.0..=edge).contains(&next) {
            next = edge;
            self.turn = 0.0;
        }
        self.angle = next.clamp(-limit, limit);
        if near {
            // Go back slowly to the usual limit.
            if self.angle > edge {
                self.angle -= 0.006;
            } else if self.angle < -edge {
                self.angle += 0.006;
            }
        }
    }

    /// `UpdateDirection`: `CameraDefault`'s, but more than a quarter turn
    /// goes around the side the camera is on.
    fn update_local_direction(&mut self) {
        let goal = rotation(Vec3::Y, self.angle) * (self.target - self.position);
        if flat(self.direction).dot(flat(goal)) < 0.0 && !self.is_target_near() {
            let mut step = if self.angle <= 0.0 { 10f32 } else { -10.0 }.to_radians();
            if self.angle.abs() > std::f32::consts::FRAC_PI_2 {
                step = -step;
            }
            self.direction = rotation(Vec3::Y, step) * self.direction;
        }
        self.update_direction();
    }

    /// The first half of `KeepOutOfWalls`: with a wall in between, turns to
    /// the nearest free angle.
    fn turn_out_of_walls(&mut self, terrain: &Terrain) {
        let CameraPose {
            position, interest, ..
        } = self.camera;
        if self.is_target_near()
            || self
                .stage
                .cast(terrain, self.position, position)
                .is_none_or(|hit| hit.normal.y.abs() >= 0.9)
        {
            return;
        }
        let limit = self.angle_limit_at(1.0);
        let way = (self.position - self.target).normalize_or_zero() * position.distance(interest);
        let mut best: Option<(f32, f32)> = None;
        let mut angle = limit;
        loop {
            let end = interest + rotation(Vec3::Y, angle) * way;
            let distance = end.distance_squared(position);
            if best.is_none_or(|(d, _)| distance < d)
                && self.stage.cast(terrain, self.position, end).is_none()
            {
                best = Some((distance, angle));
            }
            if angle <= -limit {
                break;
            }
            angle = (angle - 10f32.to_radians()).max(-limit);
        }
        if let Some((_, angle)) = best {
            self.angle += (angle - self.angle) * 0.2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_pose_framed, place, world};
    use super::*;
    use crate::stage_mesh::tests::quad;

    fn started(w: &BattleWorld) -> LocalCamera {
        let mut c = LocalCamera::new(CameraParams::STAND_IN);
        c.reset(w);
        c
    }

    fn run(c: &mut LocalCamera, w: &BattleWorld, frames: usize) {
        for _ in 0..frames {
            c.update(w);
            let p = c.pose();
            assert!(p.position.is_finite() && p.interest.is_finite() && p.fov_y.is_finite());
        }
    }

    #[test]
    fn frames_both_fighters_whatever_the_lock_on() {
        for locked in [Some(1), None] {
            for (distance, height) in [(3.0, 0.0), (12.0, 4.0), (25.0, -15.0), (60.0, 15.0)] {
                let mut w = world();
                w.fighters[0].lock_on = locked;
                let air = Vec3::Y * 40.0;
                place(&mut w, air, air + Vec3::new(0.0, height, distance));
                let mut c = started(&w);
                run(&mut c, &w, 240);
                let what = format!("locked {locked:?}, distance {distance}, height {height}");
                assert_pose_framed(&c.pose(), &w, &what);
            }
        }
    }

    #[test]
    fn view_does_not_jump_while_the_target_circles() {
        let mut w = world();
        let mut c = started(&w);
        run(&mut c, &w, 60);
        for frame in 0..720 {
            let last = c.pose();
            let (s, k) = math::sin_cos(frame as f32 * 0.03);
            place(&mut w, Vec3::ZERO, Vec3::new(s, 0.0, k) * 12.0);
            run(&mut c, &w, 1);
            let moved = c.pose().position.distance(last.position);
            assert!(moved < 0.6, "frame {frame}: {moved}");
        }
        run(&mut c, &w, 60);
        assert_pose_framed(&c.pose(), &w, "after circling");
    }

    #[test]
    fn leaves_the_middle_of_the_line() {
        let w = world();
        let mut c = started(&w);
        c.common.angle = 0.0;
        run(&mut c, &w, 120);
        let edge = c.common.angle_limit;
        assert!(edge > 0.0 && c.common.angle.abs() >= edge * 0.19);
    }

    #[test]
    fn changes_sides_only_in_the_nearer_targets_throw() {
        let w = world();
        let mut c = started(&w);
        run(&mut c, &w, 60);
        let (_, (index, mut target)) = c.subjects(&w).unwrap();
        assert!(!c.common.should_swap(&target));
        target.throwing = true;
        // The camera is behind the first player.
        assert!(!c.common.should_swap(&target));
        c.common.shown.position = target.center + Vec3::Z * 3.0;
        assert!(c.common.should_swap(&target));

        // From the other side both are framed again.
        c.subject = index;
        run(&mut c, &w, 240);
        assert_pose_framed(&c.pose(), &w, "other side");
        let p = c.pose().position;
        assert!(p.distance(w.fighters[1].position) < p.distance(w.fighters[0].position));
    }

    #[test]
    fn turns_away_from_a_wall_beside_the_player() {
        let mut w = world();
        let start = started(&w);
        // In the way on the camera's side only.
        let side = start.pose().position.x.signum();
        assert!(start.common.angle != 0.0);
        let wall = quad(
            Vec3::new(0.2 * side, 0.0, -1.5),
            Vec3::X * 20.0 * side,
            Vec3::Y * 30.0,
        );
        // Both windings, so that the wall stops the camera from either side.
        let back = wall.map(|[a, b, c]| [a, c, b]);
        let mesh = StageMesh::new(wall.into_iter().chain(back)).unwrap();
        w.terrain = Arc::new(Terrain::Mesh(mesh));
        let mut c = started(&w);
        let before = c.common.angle;
        c.common.shown = start.common.shown;
        c.common.camera = start.common.camera;
        c.common.turn_out_of_walls(&w.terrain);
        assert!(
            (c.common.angle - before) * before < 0.0,
            "{before} -> {}",
            c.common.angle
        );
        run(&mut c, &w, 240);
        assert_pose_framed(&c.pose(), &w, "beside a wall");
    }
}
