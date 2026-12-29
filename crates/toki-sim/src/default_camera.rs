//! The usual battle camera: behind the player, looking at the target.
//!
//! Ported from the decomp's `CameraDefault` (`src/DBXV2/Game/Battle/
//! CameraDefault.cpp`) and the parts of `CameraBase` it runs every frame.
//! Function names follow the decomp. Like the free camera it is presentation
//! only: it reads the battle and never feeds back, except for the yaw that
//! each player's stick is relative to.
//!
//! Shakes, timed views and a move's camera tracks are in
//! [`crate::camera_effects`].
//!
//! The close views of some moves are in `scene.rs`.
//!
//! Not ported: other things to look at than the target (`CameraLookObject`),
//! the sets for giant transformations, fog below the ground and
//! `HideNearMobs`.
//!
//! The framing values come from the game's `camera.cam`
//! ([`toki_formats::camera`]).

mod local;
mod result;
mod scene;
mod scouter;

use std::sync::Arc;

use glam::{Quat, Vec3};
use toki_formats::camera::{
    COMMON_RECORD, CameraIds, CameraTable, CloseView, SIZE_COUNT, ViewData, ViewKind, ViewSet,
};
use toki_formats::camera_scene::CameraScenes;

pub use local::LocalCamera;
pub use scouter::ScouterCamera;

use scene::SceneCamera;

use crate::camera_effects::{CameraEffects, CameraTracks, EffectView, Origin};
use crate::math;
use crate::mob_state::MobStateId;
use crate::stage_mesh::{SphereHit, StageMesh};
use crate::terrain::Terrain;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, FIXED_DT, Fighter};

/// `g_slideDegrees141486d34`: one degree.
const SLIDE_YAW: f32 = 0.017_453_3;
/// `g_slidePitch141486d3c`: 0.15 degrees.
const SLIDE_PITCH: f32 = 0.002_618;
const SAME_POINT: f32 = 1.192_092_9e-7;

/// Vertical field of view without a target, in degrees. The game reads it
/// from the stage's `.map` header, but every battle stage has this value.
pub(crate) const FREE_FOV_Y: f32 = 45.0;
/// Size classes from here on are giants.
const GIANT: usize = 5;

/// The records a fighter uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraParams {
    /// The fighter's own record (`m_dataSubject3c8`).
    pub usual: ViewData,
    /// Against targets of size class 5 (`m_dataKind5_3d8`).
    pub giant: ViewData,
    /// Against targets of size class 6 (`m_dataKind6_3f8`).
    pub huge: ViewData,
    /// Record 999 (`m_dataCommon3d0`): the camera without a target.
    pub common: ViewData,
}

impl CameraParams {
    /// The game's own framing for a character; `None` for an empty table.
    pub fn from_table(table: &CameraTable, ids: CameraIds) -> Option<Self> {
        let get = |id| table.get_or_default(id).copied();
        Some(Self {
            usual: get(ids.usual)?,
            giant: get(ids.giant)?,
            huge: get(ids.huge)?,
            common: get(COMMON_RECORD)?,
        })
    }

    /// Used when the game's table is not loaded. The values are chosen for
    /// this engine so that both fighters are framed sensibly.
    pub const STAND_IN: Self = {
        let near = ViewSet {
            distance: 4.0,
            interest_rate: 0.5,
            turn_rate: 24.0,
            height_rate: 0.15,
            fov_y: 45.0,
            height: 2.0,
            distance_below: 0.5,
            pitch_up: 60.0,
            distance_above: 0.5,
            pitch_down: 60.0,
            kinds: [ViewKind {
                distance_rate: 1.0,
                angle: 24.0,
                height: 0.9,
            }; SIZE_COUNT],
        };
        let far = ViewSet {
            distance: 30.0,
            turn_rate: 30.0,
            fov_y: 40.0,
            height: 15.0,
            pitch_up: 70.0,
            pitch_down: 70.0,
            kinds: [ViewKind {
                distance_rate: 0.85,
                angle: 10.0,
                height: 1.2,
            }; SIZE_COUNT],
            ..near
        };
        let common = ViewSet {
            turn_rate: 1.2,
            kinds: [ViewKind {
                distance_rate: 0.5,
                angle: 70.0,
                height: 0.35,
            }; SIZE_COUNT],
            ..near
        };
        let standing = CloseView {
            bone: 0,
            position: [-0.45, -0.1, -1.0],
            interest: [-0.35, -0.15, -0.5],
        };
        let lying = CloseView {
            bone: 1,
            position: [-0.5, 1.2, 1.0],
            interest: [0.7, -1.0, 0.2],
        };
        let usual = ViewData {
            near,
            far,
            close: [standing, lying, lying],
        };
        Self {
            usual,
            giant: usual,
            huge: usual,
            common: ViewData {
                near: common,
                far: common,
                ..usual
            },
        }
    };
}

/// What stops the camera on a stage.
#[derive(Debug, Clone)]
pub struct CameraStage {
    /// Triangles on the layers that stop the camera. `None`: the fighters'
    /// own terrain.
    pub mesh: Option<StageMesh>,
    /// `CameraBase::GetWallDistance`: the radius the camera keeps from walls.
    pub wall_distance: f32,
}

impl Default for CameraStage {
    fn default() -> Self {
        Self {
            mesh: None,
            wall_distance: 0.2,
        }
    }
}

impl CameraStage {
    /// The settings for the stage with this code.
    pub fn new(code: &str, mesh: Option<StageMesh>) -> Self {
        Self {
            mesh,
            // The one stage the game makes an exception for.
            wall_distance: if code == "BFsei" { 0.4 } else { 0.2 },
        }
    }

    /// `StopAtWall` and `StopAtHit`: where the camera is stopped on its way.
    pub(crate) fn cast(&self, terrain: &Terrain, from: Vec3, to: Vec3) -> Option<SphereHit> {
        self.cast_sphere(terrain, from, to, self.wall_distance)
    }

    /// Whether anything is between two points. The game casts a ray; this is
    /// a sphere of a millimetre.
    pub(crate) fn blocks(&self, terrain: &Terrain, from: Vec3, to: Vec3) -> bool {
        self.cast_sphere(terrain, from, to, 0.001).is_some()
    }

    fn cast_sphere(
        &self,
        terrain: &Terrain,
        from: Vec3,
        to: Vec3,
        radius: f32,
    ) -> Option<SphereHit> {
        match &self.mesh {
            Some(mesh) => mesh.cast_sphere(from, to, radius),
            None => terrain.cast_sphere(from, to, radius),
        }
    }
}

/// The player's camera input for one tick. Only turns the camera while there
/// is no target.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraStick {
    /// Right stick: `+x` right, `+y` up.
    pub stick: (f32, f32),
    /// Mouse movement in pixels, `+y` down.
    pub mouse: (f32, f32),
}

impl CameraStick {
    fn is_moved(&self) -> bool {
        self.stick.0.abs() > 0.05 || self.stick.1.abs() > 0.05 || self.mouse != (0.0, 0.0)
    }
}

/// What the camera shows: `EmCamera`'s position, interest, roll and FOV.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub position: Vec3,
    pub interest: Vec3,
    pub fov_y: f32,
    /// Turn around the view direction, in radians.
    pub roll: f32,
}

impl Default for CameraPose {
    fn default() -> Self {
        Self {
            position: Vec3::new(-5.0, 2.0, -5.0),
            interest: Vec3::Y,
            fov_y: FREE_FOV_Y.to_radians(),
            roll: 0.0,
        }
    }
}

/// What the camera reads from a fighter.
#[derive(Debug, Clone, Copy)]
struct Subject {
    /// `CameraBase::vf62`: the point the camera follows, about chest high.
    /// The game takes the pelvis if that is higher, as in some flips.
    center: Vec3,
    /// `CameraBase::vf63`: the same for a giant target.
    giant_center: Vec3,
    size: usize,
    facing: Vec3,
    airborne: bool,
    /// `m_state15c0 == 4`.
    jumping: bool,
    /// `IsBacFrom300`: attacking.
    attacking: bool,
    /// `IsThrowAction`.
    throwing: bool,
    floor: f32,
}

impl Subject {
    fn of(f: &Fighter) -> Self {
        let feet = f.position - Vec3::Y * FIGHTER_HALF_HEIGHT;
        Self {
            center: feet + Vec3::Y * (f.view_height * 1.2),
            giant_center: feet + Vec3::Y * (f.view_height * 2.2),
            size: f.size_class.min(SIZE_COUNT - 1),
            facing: f.facing,
            airborne: f.airborne,
            jumping: f.state.id == MobStateId::Jump,
            attacking: f.mob_action.is_active() && f.mob_action.action_id() >= 300,
            throwing: f.mob_action.is_active()
                && matches!(f.mob_action.action_id(), 410 | 415 | 421 | 426),
            floor: f.floor,
        }
    }
}

/// `CameraDefault`. Angles are in radians.
#[derive(Debug, Clone)]
pub struct DefaultCamera {
    pub params: CameraParams,
    pub stage: Arc<CameraStage>,
    /// The close views that moves bring on.
    pub scenes: Arc<CameraScenes>,
    /// Scales the stick and mouse (`m_stickRate460`); negative inverts.
    pub stick_rate: (f32, f32),
    pub(crate) effects: CameraEffects,
    pub(crate) tracks: CameraTracks,
    /// The one that is on (`m_scene500`).
    pub(crate) scene: SceneCamera,
    /// The view being built (`m_camera008`).
    camera: CameraPose,
    /// Last frame's view before walls and ground (`m_prevCamera010`).
    previous: CameraPose,
    /// Shares of the way to the new view per frame.
    position_rate: f32,
    interest_rate: f32,
    /// Fighter index of the target of the last frame (`m_target3a8`).
    locked: Option<usize>,
    /// Size class the view is made for: the target's, or the last one's
    /// (`m_kind3b0`).
    size: usize,
    distance_blend: f32,
    height_blend: f32,
    position: Vec3,
    last_position: Vec3,
    target: Vec3,
    last_target: Vec3,
    /// The way the camera looks (`m_direction440`).
    direction: Vec3,
    shown: CameraPose,
    /// Between the view and the line to the target (`m_angle490`).
    angle: f32,
    angle_limit: f32,
    /// Running turn to the angle limit (`m_turn49c`).
    turn: f32,
    snap_direction: bool,
    /// Player's pitch and yaw without a target (`m_vector030`).
    input_pitch: f32,
    input_yaw: f32,
    /// View before the player's input.
    input_view: CameraPose,
    sliding: bool,
    slide_side: f32,
    stick_turn: f32,
    slide_turn: f32,
    hover_time: f32,
    /// Another camera's view is still being left (`m_word310`).
    blending: bool,
    /// Take the next view at once.
    jump: bool,
    /// Position and interest of the view after the fight, while it is on.
    result: Option<(Vec3, Vec3)>,
    /// The same view of the fighter before they were put back.
    left_at: Option<(Vec3, Vec3)>,
}

impl DefaultCamera {
    pub fn new(params: CameraParams) -> Self {
        let pose = CameraPose::default();
        Self {
            params,
            stage: Arc::default(),
            scenes: Arc::default(),
            stick_rate: (1.0, 1.0),
            effects: CameraEffects::default(),
            tracks: CameraTracks::default(),
            scene: SceneCamera::default(),
            camera: pose,
            previous: pose,
            position_rate: 0.5,
            interest_rate: 0.5,
            locked: None,
            size: 0,
            distance_blend: 0.5,
            height_blend: 0.0,
            position: Vec3::ZERO,
            last_position: Vec3::ZERO,
            target: Vec3::Z * 0.1,
            last_target: Vec3::Z * 0.1,
            direction: Vec3::Z,
            shown: pose,
            angle: 0.0,
            angle_limit: 0.0,
            turn: 0.0,
            snap_direction: false,
            input_pitch: 0.0,
            input_yaw: 0.0,
            input_view: pose,
            sliding: false,
            slide_side: 1.0,
            stick_turn: 0.0,
            slide_turn: 0.0,
            hover_time: 0.0,
            blending: false,
            jump: false,
            result: None,
            left_at: None,
        }
    }

    pub fn pose(&self) -> CameraPose {
        self.camera
    }

    /// Yaw of the view (`0` = `+Z`, `+π/2` = `+X`), which the player's stick
    /// is relative to.
    pub fn yaw(&self) -> f32 {
        let way = self.camera.interest - self.camera.position;
        math::atan2(way.x, way.z)
    }

    /// The ground does not move the camera while the view blends over.
    pub(crate) fn set_blending(&mut self, blending: bool) {
        self.blending = blending;
    }

    /// `vf22`: takes over from another camera's view, on the side of the
    /// fighter it was on.
    pub(crate) fn look_from(&mut self, view: &CameraPose) {
        self.camera.position = view.position;
        self.camera.interest = view.interest;
        let way = flat(view.interest - view.position);
        self.direction = way.normalize_or(self.direction);
        self.take_side(-way);
        if self.locked.is_none() {
            self.reset_target(self.direction);
        }
    }

    /// `vf23`: goes on from this side of the line to the target. `way` leads
    /// from what the camera looks at to the camera.
    fn take_side(&mut self, way: Vec3) {
        let side = flat(self.position - self.target).cross(Vec3::Y);
        let sign = if side.dot(way) > 0.0 { -1.0 } else { 1.0 };
        self.angle = self.angle_limit * 0.5 * sign;
    }

    /// `CameraScene::Update`: a close view takes the place of the usual one.
    /// Returns its roll while it is on.
    fn run_scene(&mut self, world: &BattleWorld) -> Option<f32> {
        let was_on = self.scene.is_active();
        let usual = self.camera;
        let shown = self.scene.update(world, &self.stage, &usual);
        if let Some(shown) = &shown {
            self.camera = shown.pose;
            if shown.holds {
                self.take_side(flat(shown.pose.position - shown.pose.interest));
            }
        } else if !was_on {
            return None;
        }
        // Both it and the first view after it come at once.
        self.jump = true;
        Some(shown.map_or(0.0, |shown| shown.pose.roll))
    }

    /// `vf04`: starts an effect for some seconds.
    pub(crate) fn start_effect(
        &mut self,
        kind: u16,
        time: f32,
        flags: u16,
        world: &BattleWorld,
        origin: Option<Origin>,
    ) {
        self.scene.disturb();
        let pose = self.pose();
        self.effects.start(kind, time, flags, world, &pose, origin);
    }

    /// Starts behind the player at once: `vf01`, then `vf03`.
    pub fn reset(&mut self, world: &BattleWorld) {
        let Some((subject, target)) = subjects(world) else {
            return;
        };
        *self = Self {
            stage: Arc::clone(&self.stage),
            scenes: Arc::clone(&self.scenes),
            stick_rate: self.stick_rate,
            size: subject.size,
            ..Self::new(self.params)
        };
        self.scene.reset(world);
        let facing = flat(subject.facing).normalize_or(Vec3::Z);
        self.camera.position = subject.center;
        self.camera.interest = subject.center + facing * 10.0;
        self.position = subject.center;
        self.direction = facing;
        self.reset_target(facing);
        self.update_position(&subject, target.as_ref());
        if let Some(target) = &target {
            self.direction = (target.1.center - subject.center).normalize_or(facing);
            self.update_blends();
            // Start to one side of the line, as `vf23` does, or the player
            // would stand in front of the target.
            self.angle = self.angle_limit_at(self.distance_blend) * 0.5;
            self.snap_direction = true;
            self.update_position(&subject, Some(target));
        }
        self.keep_out_of_walls(target.as_ref(), &subject, &world.terrain);
        self.keep_above_ground(&subject, 0.1, 0.3);
        self.shown = self.camera;
        self.camera.fov_y = self.fov_y();
        self.previous = self.camera;
        self.position_rate = 0.5;
        self.interest_rate = 0.5;
    }

    /// `vf02`: one 60 Hz frame.
    pub fn update(&mut self, world: &BattleWorld, stick: &CameraStick) {
        let Some((subject, target)) = subjects(world) else {
            return;
        };
        if self.follow_result(world) {
            return;
        }
        self.camera.position = self.shown.position;
        self.camera.interest = self.shown.interest;
        let scenes = Arc::clone(&self.scenes);
        self.scene.watch(world, &scenes, &self.previous);
        self.update_blends();
        self.update_position(&subject, target.as_ref());
        self.update_input(stick);
        let roll = self.run_scene(world);
        self.shown = self.camera;
        // Not while the camera is near height 0.
        self.update_hover(subject.airborne && self.shown.position.y >= 0.1, 0.03);
        self.follow();
        if let Some(roll) = roll {
            self.camera.roll = roll;
            self.previous.roll = roll;
        }
        self.run_effects(world, stick.is_moved());
        self.tracks.update(&mut self.camera, world, &self.stage);
        self.keep_out_of_walls(target.as_ref(), &subject, &world.terrain);
        self.keep_above_ground(&subject, 0.1, 0.3);
        // The camera must not be at the point it looks at.
        if (self.camera.position - self.camera.interest)
            .abs()
            .max_element()
            <= SAME_POINT
        {
            self.camera.position += Vec3::X;
        }
    }

    /// `CameraBase::vf37`.
    fn run_effects(&mut self, world: &BattleWorld, moved: bool) {
        let after = self.effects.run(&mut EffectView {
            world,
            stage: &self.stage,
            camera: &mut self.camera,
            previous: &mut self.previous,
            position_rate: self.position_rate,
            interest_rate: self.interest_rate,
            moved,
        });
        if after.look_from {
            let view = self.camera;
            self.look_from(&view);
        }
        if after.jump {
            // The game goes there in the same frame, this in the next one.
            self.jump = true;
        }
    }

    /// `CameraBase::vf30`-`vf34`: goes a share of the way from the last view.
    fn follow(&mut self) {
        let (last, now) = (self.previous, &mut self.camera);
        let (position, interest) = if std::mem::take(&mut self.jump) {
            (1.0, 1.0)
        } else {
            self.effects
                .follow_rates(self.position_rate, self.interest_rate)
        };
        now.position = now.position.lerp(last.position, 1.0 - position);
        now.interest = now.interest.lerp(last.interest, 1.0 - interest);
        now.roll = last.roll * 0.9;
        let fov_y = if self.effects.zooms() {
            self.fov_y()
        } else {
            FREE_FOV_Y.to_radians()
        };
        self.camera.fov_y = (last.fov_y - fov_y) * 0.9 + fov_y;
        self.previous = self.camera;
    }

    /// Stops active camera tracks, preserving the last track-modified FOV and
    /// roll in `previous` so [`Self::follow`] eases back smoothly instead of
    /// snapping in a single frame.
    pub(crate) fn reset_tracks(&mut self) {
        if self.tracks.is_enabled() {
            self.previous.fov_y = self.camera.fov_y;
            self.previous.roll = self.camera.roll;
        }
        self.tracks.reset();
    }

    /// `CameraBase::SnapRates`: from now on takes each new view at once.
    fn snap_rates(&mut self) {
        self.position_rate = 1.0;
        self.interest_rate = 1.0;
    }

    fn fov_y(&self) -> f32 {
        if self.locked.is_none() {
            return FREE_FOV_Y.to_radians();
        }
        self.blend(|s| s.fov_y, self.distance_blend).to_radians()
    }

    /// The record in use (`m_data3c0`).
    fn data(&self) -> &ViewData {
        match self.size {
            0..GIANT => &self.params.usual,
            GIANT => &self.params.giant,
            _ => &self.params.huge,
        }
    }

    /// The common record's values for the size class.
    fn common_kind(&self) -> ViewKind {
        self.params.common.near.kinds[self.size]
    }

    fn blend(&self, value: impl Fn(&ViewSet) -> f32, t: f32) -> f32 {
        let data = self.data();
        let (near, far) = (value(&data.near), value(&data.far));
        (far - near) * t.clamp(0.0, 1.0) + near
    }

    fn update_blends(&mut self) {
        let ViewData { near, far, .. } = *self.data();
        let way = self.target - self.position;
        self.distance_blend = blend_between(way.length(), near.distance, far.distance);
        self.height_blend = blend_between(way.y.abs(), near.height, far.height);
    }

    /// Follows changes of the lock-on (the part of `UpdateTarget` for an
    /// ordinary target).
    fn update_target(&mut self, subject: &Subject, target: Option<usize>) {
        if self.locked == target {
            return;
        }
        self.locked = target;
        self.input_pitch = 0.0;
        self.input_yaw = 0.0;
        self.angle = 0.0;
        self.direction = (self.camera.interest - self.camera.position).normalize_or(self.direction);
        if target.is_none() {
            self.direction = flat(subject.facing).normalize_or(Vec3::Z);
            self.sliding = false;
            self.slide_side = 1.0;
            self.reset_target(self.direction);
        }
    }

    /// Without a target, looks along a direction.
    fn reset_target(&mut self, dir: Vec3) {
        self.target = self.position + dir;
        self.last_target = self.target;
        self.angle = 0.0;
        self.angle_limit = 0.0;
        self.input_pitch = 0.0;
        self.input_yaw = 0.0;
    }

    fn update_position(&mut self, subject: &Subject, target: Option<&(usize, Subject)>) {
        if let Some((_, t)) = target {
            self.size = t.size;
        }
        self.update_target(subject, target.map(|t| t.0));
        self.last_position = self.position;
        self.last_target = self.target;
        self.position = subject.center;
        let common = self.common_kind();
        match target {
            Some((_, t)) if self.size == GIANT => self.target = t.giant_center,
            Some((_, t)) => self.target = t.center,
            None => {
                self.position.y += common.height;
                self.target += self.position - self.last_position;
            }
        }
        lower_target(self.position.y, &mut self.target.y);
        if let Some((_, t)) = target {
            self.update_angle(subject, t);
        }
        self.update_direction();
        self.place_camera(target.is_some(), |c| c.limit_pitch(c.direction.y, 0.000_01));
    }

    /// The second half of `UpdatePosition`: the view for the followed points
    /// and the direction. `limit_pitch` changes the direction and returns
    /// how much farther away the camera has to be.
    fn place_camera(&mut self, has_target: bool, limit_pitch: impl Fn(&mut Self) -> f32) {
        let common = self.common_kind();
        let way = self.target - self.position;
        let mut half = way * 0.5;
        let mut distance = half.length();
        if !has_target {
            distance += common.distance_rate;
        }
        half.y *= self.direction.y.abs();
        distance = distance * 1.2 + 3.0 + limit_pitch(self);
        let height = self.blend(|s| s.kinds[self.size].height, self.height_blend);
        let behind = self.position + half - self.direction * distance + Vec3::Y * (height - 0.25);
        // The rate shortens the way from the fighter, not from the middle.
        let rate = self.blend(|s| s.kinds[self.size].distance_rate, self.distance_blend);
        let mut position = self.position + (behind - self.position) * rate;

        let share = self.blend(|s| s.interest_rate, self.distance_blend);
        let mut interest = self.position + way * share;
        if has_target {
            interest += (position - interest).normalize_or_zero() * 1.7;
            let above = self.position.y - self.target.y;
            let data = self.data();
            let rate = if above < -3.0 {
                data.near.height_rate
            } else if above > 3.0 {
                data.far.height_rate
            } else {
                0.0
            };
            position.y -= above * rate;
        }
        self.camera.position = position;
        self.camera.interest = interest;
    }

    fn is_target_near(&self) -> bool {
        self.locked.is_some()
            && self.size < GIANT
            && flat(self.position - self.target).length() < self.data().near.distance * 0.5
    }

    /// `GetAngleLimit`, in radians.
    fn angle_limit_at(&self, t: f32) -> f32 {
        self.blend(|s| s.kinds[self.size].angle, t)
            .to_radians()
            .max(0.0)
    }

    /// Share of the way the direction turns per frame.
    fn turn_rate(&self) -> f32 {
        self.blend(|s| s.turn_rate, self.distance_blend) * (1.0 / 300.0)
    }

    /// Keeps the angle to the target line while both fighters move.
    fn update_angle(&mut self, subject: &Subject, target: &Subject) {
        let dir = (self.target - self.position).normalize_or_zero();
        let last_dir = (self.last_target - self.last_position).normalize_or_zero();
        let moved = self.target.distance_squared(self.last_target);
        self.angle_limit = self.angle_limit_at(self.distance_blend);
        let near = self.is_target_near();
        let limit = if near {
            std::f32::consts::PI
        } else {
            self.angle_limit
        };

        let view = self.camera.interest - self.camera.position;
        let right = Vec3::Y.cross(view).normalize_or(Vec3::X);
        if right.dot(last_dir) * right.dot(dir) < 0.0 && moved < 25.0 {
            // They changed sides on the screen.
            if near && (subject.jumping || target.jumping) {
                if self.angle != 0.0 {
                    let sign = if self.angle < 0.0 { 1.0 } else { -1.0 };
                    self.angle = (std::f32::consts::PI - self.angle.abs()) * sign;
                }
            } else {
                self.angle = -self.angle;
            }
        }
        if self.angle == 0.0 {
            self.last_position = self.camera.position;
            self.last_target = self.camera.interest;
            self.direction = view.normalize_or(self.direction);
        }
        // How far the line turned, so that the view does not turn with it.
        // The sign of `GetAxisAngle` (0x140279130) is not decompiled; this
        // one keeps the camera where it is, as `CameraLocal`'s
        // `GetEulerAngles` does.
        let now = flat(self.target - self.position).normalize_or_zero();
        let last = flat(self.last_target - self.last_position).normalize_or_zero();
        let change = math::atan2(now.cross(last).y, now.dot(last));

        if subject.attacking {
            // `StartTurn`: swing out to the side the camera is on.
            let sign = if self.angle < 0.0 { -1.0 } else { 1.0 };
            self.turn = self.turn_rate() * sign;
        }
        self.angle = (self.turn + change + self.angle).clamp(-limit, limit);
        let edge = self.angle_limit;
        if self.turn < 0.0 && !(-edge..=0.0).contains(&self.angle) {
            self.angle = -edge;
            self.turn = 0.0;
        } else if self.turn > 0.0 && !(0.0..=edge).contains(&self.angle) {
            self.angle = edge;
            self.turn = 0.0;
        }
        if near {
            // Go back slowly to the usual limit.
            if self.angle > edge {
                self.angle -= 0.006;
            } else if self.angle < -edge {
                self.angle += 0.006;
            }
        }
    }

    /// Turns the direction towards the target line, off by the angle.
    fn update_direction(&mut self) {
        let way = (self.target - self.position).normalize_or(self.direction);
        let goal = rotation(Vec3::Y, self.angle) * way;
        let rate = if std::mem::take(&mut self.snap_direction) || self.scene.is_active() {
            1.0
        } else {
            self.turn_rate().clamp(0.0, 1.0)
        };
        self.direction = self.direction.lerp(goal, rate).normalize_or(goal);
    }

    /// Keeps the direction from being too steep. Returns how much farther
    /// away the camera has to be. Above 0, `rise` selects the limit for
    /// looking up, below 0 the one for looking down. Directions flatter than
    /// `flat_angle` stay as they are.
    fn limit_pitch(&mut self, rise: f32, flat_angle: f32) -> f32 {
        let ViewData { near, far, .. } = *self.data();
        let distance = self.target.distance(self.position);
        if distance < near.height {
            return 0.0;
        }
        let dir = self.direction;
        let level = flat(dir).normalize_or_zero();
        let angle = math::acos(level.dot(dir).clamp(-1.0, 1.0));
        if angle <= flat_angle {
            return 0.0;
        }
        let pitch_limit = if rise > 0.0 {
            self.blend(|s| s.pitch_up, self.height_blend)
        } else if rise < 0.0 {
            self.blend(|s| s.pitch_down, self.height_blend)
        } else {
            45.0
        };
        let limit = pitch_limit.to_radians().min(angle);
        if limit < 85f32.to_radians() && level != Vec3::ZERO {
            let (s, c) = math::sin_cos(limit);
            self.direction = (level * c + Vec3::Y * s * rise.signum()).normalize_or(dir);
        }
        let over = angle - limit;
        if over.abs() <= 0.000_01 {
            return 0.0;
        }
        let mut range = (90.0 - pitch_limit).to_radians();
        if range <= 0.000_01 {
            range = 1.0;
        }
        let above = self.position.y - self.target.y;
        let rate = if above < 0.0 {
            self.blend(|s| s.distance_below, self.height_blend)
        } else if above > 0.0 {
            self.blend(|s| s.distance_above, self.height_blend)
        } else {
            0.0
        };
        rate * far.height.min(distance) * (over / range)
    }

    /// Turns the camera around the fighter while there is no target.
    fn update_input(&mut self, input: &CameraStick) {
        self.input_view = self.camera;
        self.stick_turn = 0.0;
        if self.locked.is_some() {
            return;
        }
        let speed = self.params.common.near.turn_rate;
        let (rate_x, rate_y) = (self.stick_rate.0 * speed, self.stick_rate.1 * speed);
        let time = FIXED_DT + FIXED_DT;
        let (x, y) = input.stick;
        if y.abs() > 0.05 {
            self.input_pitch -= y * time * rate_y;
        }
        if x.abs() > 0.05 {
            let turn = x * time * rate_x;
            self.stick_turn = turn.abs();
            self.input_yaw += turn;
        }
        let slide = self.slide_turn;
        self.slide_turn = slide * 0.7;
        self.input_yaw += slide;
        // The game has 0.05 for the mouse's pitch, ten times the yaw. Its
        // mouse units are not known, so both use the yaw's factor here.
        self.input_pitch += input.mouse.1 * 0.005 * rate_y;
        self.input_yaw += input.mouse.0 * 0.005 * rate_x;
        self.clamp_input_pitch();
        self.turn_by_input();
    }

    fn clamp_input_pitch(&mut self) {
        let limit = self.common_kind().angle.to_radians();
        self.input_pitch = self.input_pitch.clamp(-limit, limit);
    }

    /// `TurnPosition` and `TurnInterest`: turns the view before the input
    /// around the fighter.
    fn turn_by_input(&mut self) {
        let center = self.position;
        let view = self.input_view;
        let ahead = (view.interest - center).normalize_or(self.direction);
        let side = Vec3::Y.cross(ahead);
        let up = ahead.cross(side);
        let turn = rotation(up, self.input_yaw) * rotation(side, self.input_pitch);
        self.camera.position = center - turn * (center - view.position);
        self.camera.interest = center + turn * (view.interest - center);
    }

    /// Slow swaying while the fighter is in the air. `step` is the speed in
    /// radians per frame.
    fn update_hover(&mut self, floating: bool, step: f32) {
        if !floating {
            self.hover_time = 0.0;
            return;
        }
        self.hover_time = (self.hover_time + step) % std::f32::consts::TAU;
        // sin(t + 90 degrees) is cos(t).
        let wave = math::cos(self.hover_time);
        let ahead = flat(self.camera.interest - self.camera.position).normalize_or_zero();
        let right = Vec3::Y.cross(ahead);
        let sway = Vec3::Y * wave * 0.06 - right * wave * 0.01;
        self.camera.position += sway;
        self.camera.interest += sway;
    }

    fn keep_out_of_walls(
        &mut self,
        target: Option<&(usize, Subject)>,
        subject: &Subject,
        terrain: &Terrain,
    ) {
        // `StopAtWall`, and `StopAtHit` below.
        let stage = Arc::clone(&self.stage);
        let radius = stage.wall_distance;
        let stop_at_wall = |from: Vec3, to: Vec3| stage.cast(terrain, from, to);
        let position = self.camera.position;
        let mut interest = self.camera.interest;
        if target.is_some() {
            if !self.is_target_near()
                && let Some(hit) = stop_at_wall(interest, position)
                && hit.normal.y.abs() < 0.8
            {
                self.turn_to_open_side(interest, position, hit.center, &stop_at_wall);
            }
            self.stop_in_front_of_wall(terrain);
            return;
        }
        // The body never touches a wall, but the raised point the free
        // camera turns around may be inside a low ceiling.
        let center = if stop_at_wall(subject.center, self.position).is_none() {
            self.position
        } else {
            subject.center
        };
        let mut stop = position;
        match stop_at_wall(center, position) {
            Some(hit) => {
                stop = hit.center;
                if self.slide_along_wall(position.distance(stop), hit.normal) {
                    // Do the input turn again with the new angles.
                    self.turn_by_input();
                    stop = self.camera.position;
                    if let Some(hit) = stop_at_wall(center, stop) {
                        stop = hit.center;
                    }
                }
            }
            None => {
                self.sliding = false;
                self.slide_side = 1.0;
            }
        }
        interest +=
            (self.position - position).normalize_or_zero() * (position.distance(stop) + radius);
        self.camera.position = stop;
        self.camera.interest = interest;
    }

    /// With a target: brings the camera in front of the wall it is behind,
    /// and looks as much farther ahead.
    fn stop_in_front_of_wall(&mut self, terrain: &Terrain) {
        let position = self.camera.position;
        let Some(hit) = self.stage.cast(terrain, self.position, position) else {
            return;
        };
        let distance = position.distance(hit.center);
        let mut stop = hit.center;
        if distance > SAME_POINT {
            stop += (self.position - stop) * 0.5;
        }
        self.camera.position = stop;
        self.camera.interest += self.direction * distance;
    }

    /// Turns the angle to the side of the fighter with more room.
    fn turn_to_open_side(
        &mut self,
        interest: Vec3,
        position: Vec3,
        stop: Vec3,
        stop_at: &dyn Fn(Vec3, Vec3) -> Option<SphereHit>,
    ) {
        let blocked = stop.distance_squared(interest);
        let angle = math::atan2(blocked, position.distance_squared(interest) + blocked);
        let limit = self.angle_limit_at(1.0);
        let way = self.position - self.target;
        let length = way.length().max(4.0);
        let way = way.normalize_or_zero();
        let behind = self.position + way * length;
        // How far a view turned by `turn` is pushed back by a wall.
        let pushed = |turn: f32| {
            let end = behind - rotation(Vec3::Y, turn) * way * length;
            stop_at(behind, end).map_or(0.0, |hit| hit.center.distance_squared(end))
        };
        let turn = if pushed(limit) >= pushed(-limit) {
            angle - limit
        } else {
            limit - angle
        };
        self.angle += turn * 0.2;
    }

    /// Turns the camera along a steep wall it was pushed into. `false` if the
    /// surface is not steep.
    fn slide_along_wall(&mut self, distance: f32, normal: Vec3) -> bool {
        if normal.y.abs() > 0.9 {
            return false;
        }
        let Some(wall) = flat(normal).try_normalize() else {
            return false;
        };
        if !self.sliding {
            let way = flat(self.camera.position - self.position).normalize_or_zero();
            let side = Vec3::Y.cross(way);
            self.slide_side = if side.dot(wall) > 0.0 { 1.0 } else { -1.0 };
            self.sliding = true;
        }
        let length = self
            .camera
            .position
            .distance(self.camera.interest)
            .max(0.01);
        let mut turn = (distance / length + 1.0) * SLIDE_YAW * self.slide_side;
        if self.stick_turn > 0.0001 {
            turn *= 0.001;
        }
        self.slide_turn += turn;
        self.input_pitch += SLIDE_PITCH;
        self.input_yaw += self.slide_turn;
        self.clamp_input_pitch();
        true
    }

    /// Moves a camera close to the height of the fighter's floor off it, to
    /// `above` over it or `below` under it.
    fn keep_above_ground(&mut self, subject: &Subject, above: f32, below: f32) {
        if self.blending {
            return;
        }
        let y = &mut self.camera.position.y;
        let ground = subject.floor;
        if *y > ground && *y < ground + above {
            *y = ground + above;
        } else if *y < ground && *y > ground - below {
            *y = ground - below;
        } else {
            return;
        }
        self.snap_rates();
    }
}

fn subjects(world: &BattleWorld) -> Option<(Subject, Option<(usize, Subject)>)> {
    let player = world.fighters.get(world.player_index)?;
    let target = world
        .player_target()
        .and_then(|i| Some((i, Subject::of(world.fighters.get(i)?))));
    Some((Subject::of(player), target))
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// `RotationAxis`; the axis has length 1.
pub(crate) fn rotation(axis: Vec3, angle: f32) -> Quat {
    let (s, c) = math::sin_cos(angle * 0.5);
    let v = axis * s;
    Quat::from_xyzw(v.x, v.y, v.z, c)
}

/// `SetBlend`: where a value is between those of the two sets.
fn blend_between(value: f32, near: f32, far: f32) -> f32 {
    if value <= near {
        0.0
    } else if value >= far {
        1.0
    } else {
        (value - near) / (far - near)
    }
}

/// A target up to 5 above is moved towards the fighter's height, all the way
/// up to 1.
fn lower_target(height: f32, target: &mut f32) {
    let above = *target - height;
    if above > 0.0 && above < 5.0 {
        let t = if above > 1.0 {
            (5.0 - above) * 0.25
        } else {
            1.0
        };
        *target = (1.0 - t) * *target + t * height;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::stage_mesh::tests::quad;
    use crate::{PlayerInput, pad_buttons};
    use glam::Vec4;

    pub(crate) fn world() -> BattleWorld {
        let mut w = BattleWorld::new_training_arena();
        place(&mut w, Vec3::ZERO, Vec3::Z * 12.0);
        w
    }

    /// Puts the feet of player and target somewhere.
    pub(super) fn place(w: &mut BattleWorld, player: Vec3, target: Vec3) {
        for (f, feet) in w.fighters.iter_mut().zip([player, target]) {
            f.position = feet + Vec3::Y * FIGHTER_HALF_HEIGHT;
            f.floor = 0.0;
            f.airborne = feet.y > 0.2;
        }
        let way = flat(target - player).normalize();
        w.fighters[0].facing = way;
        w.fighters[1].facing = -way;
    }

    fn started(w: &BattleWorld) -> DefaultCamera {
        let mut c = DefaultCamera::new(CameraParams::STAND_IN);
        c.reset(w);
        c
    }

    fn run(c: &mut DefaultCamera, w: &BattleWorld, stick: &CameraStick, frames: usize) {
        for _ in 0..frames {
            c.update(w, stick);
            let p = c.pose();
            assert!(p.position.is_finite() && p.interest.is_finite() && p.fov_y.is_finite());
        }
    }

    /// Normalized device coordinates of a point, 16:9; `None` behind the camera.
    fn on_screen(p: &CameraPose, point: Vec3) -> Option<(f32, f32)> {
        let view = glam::camera::lh::view::look_at_mat4(p.position, p.interest, Vec3::Y);
        let proj = glam::camera::lh::proj::directx::perspective(p.fov_y, 16.0 / 9.0, 0.1, 1000.0);
        let v: Vec4 = proj * view * point.extend(1.0);
        (v.w > 0.0).then(|| (v.x / v.w, v.y / v.w))
    }

    fn assert_framed(c: &DefaultCamera, w: &BattleWorld, what: &str) {
        assert_pose_framed(&c.pose(), w, what);
    }

    pub(super) fn assert_pose_framed(pose: &CameraPose, w: &BattleWorld, what: &str) {
        for f in &w.fighters {
            let (x, y) =
                on_screen(pose, f.position).unwrap_or_else(|| panic!("{what}: {} behind", f.name));
            assert!(
                x.abs() < 0.95 && y.abs() < 0.95,
                "{what}: {} at {x}, {y}",
                f.name
            );
        }
    }

    #[test]
    fn frames_both_fighters_from_behind_the_player() {
        for distance in [3.0, 6.0, 12.0, 25.0, 60.0] {
            for height in [0.0, 4.0, 15.0] {
                if height > distance * 1.5 {
                    // Steeper than the pitch limits: not both fit.
                    continue;
                }
                for (a, b) in [(0.0, height), (height, 0.0)] {
                    let mut w = world();
                    // High enough that the ground does not stop the camera.
                    let air = Vec3::Y * 40.0;
                    place(&mut w, air + Vec3::Y * a, air + Vec3::new(0.0, b, distance));
                    let mut c = started(&w);
                    run(&mut c, &w, &CameraStick::default(), 240);
                    let what = format!("distance {distance}, heights {a} and {b}");
                    assert_framed(&c, &w, &what);
                    let p = c.pose().position;
                    assert!(
                        p.distance(w.fighters[0].position) < p.distance(w.fighters[1].position),
                        "{what}"
                    );
                }
            }
        }
    }

    #[test]
    fn view_does_not_jump_while_the_target_circles() {
        let mut w = world();
        let mut c = started(&w);
        run(&mut c, &w, &CameraStick::default(), 60);
        for frame in 0..720 {
            let last = c.pose();
            let (s, k) = math::sin_cos(frame as f32 * 0.03);
            place(&mut w, Vec3::ZERO, Vec3::new(s, 0.0, k) * 12.0);
            run(&mut c, &w, &CameraStick::default(), 1);
            let moved = c.pose().position.distance(last.position);
            assert!(moved < 0.6, "frame {frame}: {moved}");
        }
        run(&mut c, &w, &CameraStick::default(), 60);
        assert_framed(&c, &w, "after circling");
    }

    #[test]
    fn keeps_its_side_and_angle_when_the_target_moves_a_little() {
        let mut w = world();
        let mut c = started(&w);
        run(&mut c, &w, &CameraStick::default(), 120);
        let before = (c.yaw(), c.angle);
        // One degree, well within the angle limit: the view stays put.
        let (s, k) = math::sin_cos(1f32.to_radians());
        place(&mut w, Vec3::ZERO, Vec3::new(s, 0.0, k) * 12.0);
        run(&mut c, &w, &CameraStick::default(), 120);
        assert!((c.angle - before.1 + 1f32.to_radians()).abs() < 1e-3);
        assert!((c.yaw() - before.0).abs() < 0.03);
    }

    #[test]
    fn stick_turns_the_camera_only_without_a_target() {
        let mut w = world();
        let right = CameraStick {
            stick: (1.0, 0.0),
            ..Default::default()
        };
        let mut c = started(&w);
        run(&mut c, &w, &CameraStick::default(), 120);
        let yaw = c.yaw();
        run(&mut c, &w, &right, 30);
        assert!((c.yaw() - yaw).abs() < 1e-3);

        w.fighters[0].lock_on = None;
        run(&mut c, &w, &CameraStick::default(), 120);
        let yaw = c.yaw();
        run(&mut c, &w, &right, 20);
        assert!(c.yaw() - yaw > 0.3, "{} -> {}", yaw, c.yaw());
        // Around the player, at the same distance.
        let d = c.pose().position.distance(c.position);
        run(&mut c, &w, &right, 60);
        assert!((c.pose().position.distance(c.position) - d).abs() < 0.2);
        let up = CameraStick {
            stick: (0.0, -1.0),
            ..Default::default()
        };
        run(&mut c, &w, &up, 600);
        let p = c.pose();
        assert!(p.position.y > c.position.y + 2.0, "stick down looks down");
    }

    #[test]
    fn stays_in_front_of_walls() {
        for locked in [true, false] {
            let mut w = world();
            let floor = quad(
                Vec3::new(-50.0, 0.0, -50.0),
                Vec3::Z * 100.0,
                Vec3::X * 100.0,
            );
            let wall = quad(Vec3::new(-50.0, 0.0, -1.5), Vec3::X * 100.0, Vec3::Y * 30.0);
            let mesh = StageMesh::new(floor.into_iter().chain(wall)).unwrap();
            w.terrain = std::sync::Arc::new(Terrain::Mesh(mesh));
            if !locked {
                w.fighters[0].lock_on = None;
            }
            let mut c = started(&w);
            for frame in 0..300 {
                run(&mut c, &w, &CameraStick::default(), 1);
                let p = c.pose().position;
                assert!(p.z > -1.5, "locked {locked}, frame {frame}: {p}");
                assert!(p.y > 0.0);
            }
        }
    }

    #[test]
    fn stays_above_the_ground_under_a_high_target() {
        let mut w = world();
        place(&mut w, Vec3::ZERO, Vec3::new(0.0, 15.0, 12.0));
        let mut c = started(&w);
        for _ in 0..240 {
            run(&mut c, &w, &CameraStick::default(), 1);
            assert!(c.pose().position.y > 0.0, "{:?}", c.pose());
        }
    }

    #[test]
    fn camera_has_its_own_walls() {
        // A wall behind the player that only the camera's mesh has.
        let mut w = world();
        w.fighters[0].lock_on = None;
        let wall = quad(Vec3::new(-50.0, 0.0, -1.5), Vec3::X * 100.0, Vec3::Y * 30.0);
        let mut c = DefaultCamera::new(CameraParams::STAND_IN);
        c.stage = Arc::new(CameraStage::new("BFtst", StageMesh::new(wall)));
        c.reset(&w);
        run(&mut c, &w, &CameraStick::default(), 1);
        assert!(c.pose().position.z > -1.5);
        assert!(started(&w).pose().position.z < -1.5);
    }

    #[test]
    fn size_of_the_target_selects_the_record() {
        let mut params = CameraParams::STAND_IN;
        params.giant.near.kinds[5].distance_rate = 3.0;
        params.giant.far.kinds[5].distance_rate = 3.0;
        let mut w = world();
        let mut c = DefaultCamera::new(params);
        let mut distance = |size| {
            w.fighters[1].size_class = size;
            c.reset(&w);
            run(&mut c, &w, &CameraStick::default(), 240);
            c.pose().position.distance(w.fighters[0].position)
        };
        let usual = distance(2);
        assert!(distance(5) > usual * 2.0);
        assert!((distance(2) - usual).abs() < 0.01);
    }

    #[test]
    fn attacking_swings_out_to_the_angle_limit() {
        let w = world();
        let mut c = started(&w);
        let (mut s, t) = subjects(&w).unwrap();
        s.attacking = true;
        for _ in 0..60 {
            c.update_blends();
            c.update_position(&s, t.as_ref());
        }
        assert!((c.angle - c.angle_limit).abs() < 1e-5);
        assert!(c.angle_limit > 0.0);
    }

    #[test]
    fn lock_on_button_releases_and_takes_the_target() {
        let mut w = BattleWorld::new_training_arena();
        let press = PlayerInput {
            buttons: pad_buttons::RB,
            ..Default::default()
        };
        for expected in [None, Some(1)] {
            for _ in 0..5 {
                w.step(&[press]);
            }
            assert_eq!(w.player_target(), expected);
            for _ in 0..5 {
                w.step(&[PlayerInput::default()]);
            }
            assert_eq!(w.player_target(), expected);
        }
    }
}
