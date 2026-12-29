//! The close views that the usual camera goes to during some moves, such as
//! into the face for Solar Flare: `CameraScene` (`DBXV2.exe` 0x140093010 to
//! 0x140098140, not in the decomp).
//!
//! Which move brings on which view is in
//! [`toki_formats::camera_scene`]. Not ported: kind 7, which only one throw
//! uses.

use glam::{Quat, Vec3};
use toki_formats::camera_scene::{Actor, CameraScenes, Group, SceneView, scene_kind};

use super::{CameraPose, CameraStage, SAME_POINT, flat};
use crate::camera_effects::{BONE_HEAD, BONE_PELVIS};
use crate::camera_motion::tilt;
use crate::mob_action::slot;
use crate::{BattleWorld, Fighter};

/// The body moves this far before the view does.
const SLACK: f32 = 0.2;
/// Without a target, the shoulder is chosen for a point this far ahead.
const AHEAD: f32 = 2.0;
const SUPER_SLOTS: std::ops::Range<usize> = slot::SKILL0..slot::SKILL0 + 4;
const SKILL_SLOTS: std::ops::Range<usize> = slot::SKILL0..slot::SKILL0 + 9;

/// What a fighter does, as the table counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Doing {
    group: Group,
    id: i32,
    entry: Option<i32>,
}

impl Doing {
    fn of(f: &Fighter) -> Option<Self> {
        let action = &f.mob_action;
        if !action.is_active() {
            return None;
        }
        let slot = action.current_bac_slot()?;
        if !SKILL_SLOTS.contains(&slot) {
            return Some(Self {
                group: Group::Chara,
                id: action.action_id(),
                entry: None,
            });
        }
        let skill = action.active_bac().skill_info[slot - slot::SKILL0].as_ref()?;
        SUPER_SLOTS.contains(&slot).then_some(Self {
            group: Group::Super,
            id: skill.number,
            entry: Some(action.action_id() - action.current_bac_base_id()),
        })
    }

    fn brings_on(&self, view: &SceneView, chara: Option<u32>) -> bool {
        view.group == self.group
            && view.id == self.id
            && (view.entry.is_none() || self.entry.is_none() || view.entry == self.entry)
            && (view.chara.is_none() || view.chara == chara)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Delay,
    In,
    Hold,
    Out,
}

/// How the view is reached and left.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Path {
    Straight,
    /// Around the body.
    Orbit,
    /// Around the body from behind.
    Swing,
}

/// A view that is on.
#[derive(Debug, Clone, Copy)]
struct Scene {
    view: SceneView,
    stage: Stage,
    /// Frames left of the stage, and its length.
    left: f32,
    total: f32,
    /// Place and point looked at, from the body; for the kinds without a
    /// place, the way and distance to it in the world.
    position: Vec3,
    interest: Vec3,
    path: Path,
    /// On the one who holds the fighter.
    on_holder: bool,
    /// The point on the body, which lags behind.
    anchor: Vec3,
    /// What it looked at first.
    first_interest: Vec3,
}

/// The views and the one that is on.
#[derive(Debug, Clone, Default)]
pub(crate) struct SceneCamera {
    /// By [`Actor`], what they did in the last frame.
    last: [Option<Doing>; 3],
    scene: Option<Scene>,
}

/// The view to show, and what the camera does with it.
pub(crate) struct Shown {
    pub pose: CameraPose,
    /// The usual camera goes on from there.
    pub holds: bool,
}

/// Someone who holds the fighter, in a throw.
fn holder<'a>(world: &'a BattleWorld, mob: &Fighter) -> Option<&'a Fighter> {
    world.fighters.get(mob.grab.attacker_idx?)
}

impl SceneCamera {
    pub fn is_active(&self) -> bool {
        self.scene.is_some_and(|s| s.stage != Stage::Delay)
    }

    pub fn stop(&mut self) {
        self.scene = None;
    }

    /// `ResetUpVector`, which `CameraDefault::vf04` calls for each shake and
    /// other effect that starts. It also puts the view back on the fighter's
    /// pelvis, so a charged Kamehameha's camera leaves the head as it fires.
    pub fn disturb(&mut self) {
        if let Some(scene) = &mut self.scene {
            scene.view.params[6] = 0.0;
            scene.on_holder = false;
            if scene.path == Path::Swing {
                scene.path = Path::Orbit;
            }
        }
    }

    /// Takes what goes on as known, so that it does not start a view.
    pub fn reset(&mut self, world: &BattleWorld) {
        self.scene = None;
        self.last = actors(world).map(|f| f.and_then(Doing::of));
    }

    /// `SetMobs`: starts and ends views as the fighters' actions change.
    /// `usual` is the view without them.
    pub fn watch(&mut self, world: &BattleWorld, views: &CameraScenes, usual: &CameraPose) {
        let actors = actors(world);
        let Some(subject) = actors[Actor::Subject as usize] else {
            self.scene = None;
            return;
        };
        let now = actors.map(|f| f.and_then(Doing::of));
        if let Some(scene) = &mut self.scene {
            let actor = scene.view.actor as usize;
            if scene.stage == Stage::Hold
                && scene.view.hold.is_none()
                && now[actor] != self.last[actor]
            {
                scene.enter(Stage::Out);
            }
            let hurt = actors[usize::from(actor != Actor::Subject as usize)];
            if hurt.is_some_and(|f| f.state.id.is_damage_state()) {
                self.scene = None;
            }
        }
        let started = [Actor::Subject, Actor::Target, Actor::Holder].map(|actor| {
            let i = actor as usize;
            let doing = now[i].filter(|_| now[i] != self.last[i])?;
            let chara = actors[i]?.mob_action.active_bac().chara_id;
            let fits = |v: &&SceneView| v.actor == actor && doing.brings_on(v, chara);
            views.views.iter().find(fits).copied()
        });
        self.last = now;
        if let Some(view) = started.into_iter().flatten().next() {
            self.scene = Scene::start(view, world, subject, usual).or(self.scene);
        }
    }

    /// `Update`: one frame. `usual` is the view without it.
    pub fn update(
        &mut self,
        world: &BattleWorld,
        stage: &CameraStage,
        usual: &CameraPose,
    ) -> Option<Shown> {
        let scene = self.scene.as_mut()?;
        let subject = world.fighters.get(world.player_index)?;
        if !scene.advance() {
            self.scene = None;
            return None;
        }
        if scene.stage == Stage::Delay {
            return None;
        }
        let own = scene.pose(world, subject, usual);
        let share = match scene.stage {
            Stage::In => scene.left / scene.total,
            Stage::Out => 1.0 - scene.left / scene.total,
            Stage::Delay | Stage::Hold => 0.0,
        };
        let center = scene.anchor_of(world, subject);
        let pose = scene.blend(&own, usual, subject, center, share.clamp(0.0, 1.0));
        let holds = scene.stage == Stage::Hold;
        if holds
            && stage
                .cast(&world.terrain, pose.interest, pose.position)
                .is_some()
        {
            // A wall is in the way.
            self.scene = None;
            return None;
        }
        Some(Shown { pose, holds })
    }
}

/// By [`Actor`].
fn actors(world: &BattleWorld) -> [Option<&Fighter>; 3] {
    let subject = world.fighters.get(world.player_index);
    let target = world.player_target().and_then(|i| world.fighters.get(i));
    [subject, target, subject.and_then(|f| holder(world, f))]
}

/// Whether the view is on the side of the body that the camera is on.
fn is_shoulder(kind: i32) -> bool {
    use scene_kind::*;
    matches!(
        kind,
        SHOULDER | SHOULDER_ORBIT | HOLDER_SHOULDER | HOLDER_SHOULDER_ORBIT | SHOULDER_TO_TARGET
    )
}

impl Scene {
    /// The kind's init. `None` for a kind that is not ported.
    fn start(
        view: SceneView,
        world: &BattleWorld,
        subject: &Fighter,
        usual: &CameraPose,
    ) -> Option<Self> {
        use scene_kind::*;
        let [px, py, pz, ix, iy, iz, ..] = view.params;
        let (mut position, mut interest) = (Vec3::new(px, py, pz), Vec3::new(ix, iy, iz));
        let mut path = Path::Straight;
        match view.kind {
            DISTANCE | HOLDER_DISTANCE => {
                position = flat(usual.position - usual.interest).normalize_or(Vec3::Z) * px;
                interest = Vec3::ZERO;
            }
            BODY | HOLDER_BODY | SHOULDER | HOLDER_SHOULDER => {}
            BODY_ORBIT
            | HOLDER_BODY_ORBIT
            | SHOULDER_ORBIT
            | HOLDER_SHOULDER_ORBIT
            | SHOULDER_TO_TARGET => path = Path::Orbit,
            _ => return None,
        }
        if is_shoulder(view.kind) {
            let center = subject.camera_bone(BONE_PELVIS);
            let ahead = center - subject.orientation() * Vec3::Z * AHEAD;
            let target = target_center(world).unwrap_or(ahead);
            let right = flat(target - center).cross(Vec3::Y);
            let is_right = right.dot(flat(target - usual.position)) <= 0.0;
            let side = if is_right { 1.0 } else { -1.0 };
            position.x = position.x.abs() * side;
            interest.x = -interest.x.abs() * side;
        }
        let mut scene = Self {
            view,
            stage: Stage::Delay,
            left: view.delay,
            total: view.delay,
            position,
            interest,
            path,
            on_holder: matches!(
                view.kind,
                HOLDER_DISTANCE..=HOLDER_SHOULDER_ORBIT | SHOULDER_TO_TARGET
            ),
            anchor: Vec3::ZERO,
            first_interest: Vec3::ZERO,
        };
        scene.anchor = scene.anchor_of(world, subject);
        let own = scene.pose(world, subject, usual);
        scene.first_interest = own.interest;
        // The game notes which way round it goes, but its files only ask for
        // the short one.
        if scene.path == Path::Orbit && view.params[7] != 0.0 {
            scene.path = Path::Swing;
        }
        let is_nowhere = (own.position - own.interest).abs().max_element() <= SAME_POINT;
        (!is_nowhere).then_some(scene)
    }

    /// The fighter whose body the view is on.
    fn body<'a>(&self, world: &'a BattleWorld, subject: &'a Fighter) -> &'a Fighter {
        let holder = holder(world, subject).filter(|_| self.on_holder);
        holder.unwrap_or(subject)
    }

    fn anchor_of(&self, world: &BattleWorld, subject: &Fighter) -> Vec3 {
        let body = self.body(world, subject);
        match self.view.params[6].round() as i32 {
            0 => body.camera_bone(BONE_PELVIS),
            1 => body.camera_bone(BONE_HEAD),
            _ => body.feet(),
        }
    }

    fn length(&self, stage: Stage) -> f32 {
        match stage {
            Stage::Delay => self.view.delay,
            Stage::In => self.view.blend_in,
            Stage::Hold => self.view.hold.unwrap_or(f32::INFINITY),
            Stage::Out => self.view.blend_out,
        }
    }

    fn enter(&mut self, stage: Stage) {
        self.stage = stage;
        self.total = self.length(stage);
        self.left = self.total;
    }

    /// One frame on. Returns whether it is still on.
    fn advance(&mut self) -> bool {
        self.left -= 1.0;
        while self.left <= 0.0 {
            let next = match self.stage {
                Stage::Delay => Stage::In,
                Stage::In => Stage::Hold,
                Stage::Hold => Stage::Out,
                Stage::Out => return false,
            };
            self.enter(next);
        }
        true
    }

    /// The kind's update: its own view.
    fn pose(&mut self, world: &BattleWorld, subject: &Fighter, usual: &CameraPose) -> CameraPose {
        let anchor = self.anchor_of(world, subject);
        if matches!(
            self.view.kind,
            scene_kind::DISTANCE | scene_kind::HOLDER_DISTANCE
        ) {
            self.anchor = anchor;
            return CameraPose {
                position: anchor + self.position,
                interest: anchor,
                roll: 0.0,
                ..*usual
            };
        }
        let behind = anchor - self.anchor;
        self.anchor += behind.normalize_or_zero() * (behind.length() - SLACK).max(0.0);
        let axes = subject.camera_axes();
        let mut pose = CameraPose {
            position: self.anchor + axes * self.position,
            interest: self.anchor + axes * self.interest,
            roll: 0.0,
            ..*usual
        };
        if self.view.kind == scene_kind::SHOULDER_TO_TARGET
            && self.stage != Stage::Delay
            && let Some(target) = target_center(world)
        {
            let way = target - self.first_interest;
            pose.interest = self.first_interest + way.clamp_length_max(self.view.params[8]);
        }
        if self.view.params[6].round() == 1.0 {
            pose.roll = tilt(&pose, axes * Vec3::Y);
        }
        pose
    }

    /// The view at this `share` of the usual one.
    fn blend(
        &self,
        own: &CameraPose,
        usual: &CameraPose,
        subject: &Fighter,
        center: Vec3,
        share: f32,
    ) -> CameraPose {
        let straight = own.position.lerp(usual.position, share);
        let (from, to) = (own.position - center, usual.position - center);
        let way = match self.path {
            Path::Straight => None,
            Path::Orbit => (straight - center).try_normalize(),
            Path::Swing => {
                let start = (own.position - own.interest).normalize_or(Vec3::Z);
                let goal = if self.stage == Stage::Out {
                    to.normalize_or(start)
                } else {
                    subject.orientation() * Vec3::Z
                };
                let turn = Quat::from_rotation_arc(start, goal.normalize_or(start));
                Some(Quat::IDENTITY.slerp(turn, share) * from.normalize_or(start))
            }
        };
        let distance = from.length() + (to.length() - from.length()) * share;
        CameraPose {
            position: way.map_or(straight, |way| center + way * distance),
            interest: own.interest.lerp(usual.interest, share),
            fov_y: own.fov_y + (usual.fov_y - own.fov_y) * share,
            roll: own.roll * (1.0 - share),
        }
    }
}

fn target_center(world: &BattleWorld) -> Option<Vec3> {
    let target = world.fighters.get(world.player_target()?)?;
    Some(target.camera_bone(BONE_PELVIS))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bac::BacFile;

    use super::*;
    use crate::default_camera::tests::world;
    use crate::default_camera::{CameraParams, CameraStick, DefaultCamera};
    use crate::mob_action::{BacSet, SkillInfo};
    use crate::scenario::demo_bac_set;

    /// Solar Flare's view, and a fully charged Kamehameha's.
    fn face() -> SceneView {
        SceneView {
            chara: None,
            actor: Actor::Subject,
            group: Group::Super,
            id: 123,
            entry: None,
            kind: scene_kind::BODY,
            blend_in: 0.0,
            blend_out: 0.0,
            hold: Some(25.0),
            delay: 0.0,
            params: [0.0, -0.2, -1.0, 0.0, -0.1, 0.0, 1.0, 0.0, 0.0],
        }
    }

    fn shoulder() -> SceneView {
        SceneView {
            kind: scene_kind::SHOULDER_ORBIT,
            blend_in: 8.0,
            hold: None,
            params: [1.8, 0.5, 1.8, 0.0, 0.5, -3.0, 1.0, 0.0, 0.0],
            ..face()
        }
    }

    /// A battle whose player has super attack 123 at hand.
    fn battle() -> (BattleWorld, i32) {
        let mut w = world();
        let demo = demo_bac_set();
        let chara = demo.slots[slot::CHARA]
            .as_ref()
            .or(demo.slots[slot::CMN].as_ref());
        let entry = chara.unwrap().entries.iter().find(|e| !e.is_empty());
        let mut set = BacSet {
            chara_id: Some(3),
            ..BacSet::clone(&demo)
        };
        set.slots[slot::SKILL0] = Some(BacFile {
            entries: vec![entry.unwrap().clone(); 2],
            ..chara.unwrap().clone()
        });
        set.skill_info[0] = Some(SkillInfo {
            number: 123,
            ..SkillInfo::default()
        });
        let first = set.base_ids[slot::SKILL0];
        w.fighters[0].mob_action.set_bac(Arc::new(set));
        (w, first)
    }

    fn camera(w: &BattleWorld, view: SceneView) -> DefaultCamera {
        let mut c = DefaultCamera::new(CameraParams::STAND_IN);
        c.scenes = Arc::new(CameraScenes { views: vec![view] });
        c.reset(w);
        for _ in 0..60 {
            c.update(w, &CameraStick::default());
        }
        c
    }

    fn pelvis(w: &BattleWorld) -> Vec3 {
        w.fighters[0].camera_bone(BONE_PELVIS)
    }

    fn head(w: &BattleWorld) -> Vec3 {
        w.fighters[0].camera_bone(BONE_HEAD)
    }

    #[test]
    fn a_super_attack_shows_the_face_for_a_while() {
        let (mut w, first) = battle();
        let mut c = camera(&w, face());
        let before = c.pose();
        assert!(w.fighters[0].mob_action.start_action(first));
        for _ in 0..25 {
            c.update(&w, &CameraStick::default());
            let ahead = w.fighters[0].facing * 1.0 - Vec3::Y * 0.2;
            assert!(c.pose().position.distance(head(&w) + ahead) < 1e-3);
        }
        c.update(&w, &CameraStick::default());
        assert!(c.pose().position.distance(before.position) < 2.0);
        assert!(!c.scene.is_active());
    }

    #[test]
    fn a_shake_moves_the_view_from_the_head_to_the_pelvis() {
        let (mut w, first) = battle();
        let mut c = camera(&w, shoulder());
        assert!(w.fighters[0].mob_action.start_action(first));
        for _ in 0..20 {
            c.update(&w, &CameraStick::default());
        }
        let height = |c: &DefaultCamera| c.pose().position.y - 0.5;
        assert!((height(&c) - head(&w).y).abs() < 1e-3);
        c.scene.disturb();
        c.update(&w, &CameraStick::default());
        // It stops short of it.
        assert!((height(&c) - pelvis(&w).y - SLACK).abs() < 1e-3);
        assert!(c.scene.is_active());
    }

    #[test]
    fn a_view_can_be_for_one_character_or_one_entry() {
        let (mut w, first) = battle();
        assert!(w.fighters[0].mob_action.start_action(first + 1));
        for (chara, entry, starts) in [
            (Some(3), None, true),
            (Some(4), None, false),
            (None, Some(1), true),
            (None, Some(0), false),
        ] {
            let (idle, _) = battle();
            let mut c = camera(
                &idle,
                SceneView {
                    chara,
                    entry,
                    ..face()
                },
            );
            c.update(&w, &CameraStick::default());
            assert_eq!(c.scene.is_active(), starts, "{chara:?} {entry:?}");
        }
    }

    #[test]
    fn the_shoulder_is_on_the_side_of_the_camera_until_the_action_ends() {
        let (mut w, first) = battle();
        let mut c = camera(&w, shoulder());
        let right = w.fighters[0].facing.cross(Vec3::Y);
        let side = |c: &DefaultCamera, w: &BattleWorld| (c.pose().position - head(w)).dot(right);
        let before = side(&c, &w);
        assert!(before.abs() > 0.1);
        assert!(w.fighters[0].mob_action.start_action(first));
        c.update(&w, &CameraStick::default());
        // The usual view first catches up with where it was going.
        c.update(&w, &CameraStick::default());
        let mut far = c.pose().position.distance(head(&w));
        for _ in 0..7 {
            c.update(&w, &CameraStick::default());
            let now = c.pose().position.distance(head(&w));
            assert!(now < far);
            far = now;
        }
        assert!((side(&c, &w) - 1.8 * before.signum()).abs() < 1e-3);
        for _ in 0..200 {
            c.update(&w, &CameraStick::default());
        }
        assert!(c.scene.is_active());
        w.fighters[0].mob_action.stop();
        c.update(&w, &CameraStick::default());
        assert!(!c.scene.is_active());
    }
}
