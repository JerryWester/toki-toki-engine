//! The battle cameras of one screen and the change from one to another.
//!
//! Ported from the decomp's `CameraSystem` (`src/DBXV2/Game/Battle/
//! CameraSystem.cpp`), with the four of its ten cameras that exist here. Only
//! the camera in use is updated; the one before keeps its last view, from
//! which the picture blends over. Like the cameras it is presentation only.
//!
//! It also watches the fighters' actions and hits for the camera items they
//! start. In the game `MobAction` (0x1400f7d50) and `Mob::vf75` report them.
//!
//! Not ported: the extra views of `AddViews` other than the end of the intro,
//! and the flags only skills use (`FLAG_KEEP_SIDE`, `FLAG_KEEP_TRACKS`,
//! `FLAG_SKIP_BLEND`).

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use toki_formats::bac::{BacCamera, camera_flags};
use toki_formats::camera_scene::CameraScenes;

use crate::camera_effects::{CameraTracks, Origin, Struck, kind};
use crate::camera_motion::MotionCamera;
use crate::default_camera::{
    CameraParams, CameraPose, CameraStage, CameraStick, DefaultCamera, LocalCamera, ScouterCamera,
};
use crate::demo::{Demo, VIEW_LEAVE_TICKS, VIEW_LEAVES};
use crate::dual::Stage;
use crate::mob_action::{PictureSplit, Trigger};
use crate::vibration::{MIDDLE, Pulse, STRONG, WEAK};
use crate::{BattleWorld, FIXED_DT};

/// Frames the game usually takes to go from one camera to another.
pub const BLEND_FRAMES: u32 = 15;
/// Frames into and out of the scouter's view (`Mob::Func0D7030`).
const SCOUTER_FRAMES: u32 = 7;

/// `GetInputRateIndex` counts these steps of the camera speed option.
const STICK_RATES: [f32; 10] = [0.2, 0.4, 0.6, 0.8, 1.0, 1.2, 1.4, 1.8, 2.0, 2.2];

/// The player's camera options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraOptions {
    /// Turning speed, 1 to 10. 5 is the plain speed; which step the game
    /// starts with is not known.
    pub speed: u8,
    pub invert_x: bool,
    pub invert_y: bool,
}

impl Default for CameraOptions {
    fn default() -> Self {
        Self {
            speed: 5,
            invert_x: false,
            invert_y: false,
        }
    }
}

/// `CameraSystem::Index`, as far as the cameras are ported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraIndex {
    /// `CameraDefault`.
    Default,
    /// `CameraScouter`: the player looks through the scouter.
    Scouter,
    /// `CameraLocal`: two players on one screen.
    Local,
    /// `CameraMotion`: the recorded camera of a move.
    Motion,
}

/// Hits a combo needs for [`camera_flags::COMBO`].
const COMBO_HITS: u32 = 10;
/// A combo ends this many frames after its last hit. A stand-in: in the game
/// it ends when the victim recovers, and the sim has no hit reactions yet.
const COMBO_FRAMES: u32 = 60;
/// How long a recorded camera's last view can be held (`CameraFixedView`).
const HELD_FRAMES: u32 = 15;

/// What the cameras know of a fighter's action from the last frame.
#[derive(Debug, Clone)]
struct Watched {
    /// `MobAction::starts`.
    starts: u32,
    /// Last `MobAction::raw_frame` processed, so frozen hitstop ticks do not
    /// re-trigger enter/exit events.
    last_frame: i32,
    /// Whether this action started non-`STAY` camera tracks that must be
    /// cleared when the action ends (even if the item's own span ended earlier).
    started_tracks: bool,
    /// Items whose time had come.
    items: Vec<BacCamera>,
    /// Hits taken in the running combo, and frames until it ends.
    combo: u32,
    combo_rest: u32,
}

impl Default for Watched {
    fn default() -> Self {
        Self {
            starts: 0,
            last_frame: -1,
            started_tracks: false,
            items: Vec::new(),
            combo: 0,
            combo_rest: 0,
        }
    }
}

/// `CameraSystem`.
#[derive(Debug, Clone)]
pub struct CameraSystem {
    default: DefaultCamera,
    /// How it frames the first player, who can turn into someone else.
    params: CameraParams,
    scouter: ScouterCamera,
    local: LocalCamera,
    motion: MotionCamera,
    current: CameraIndex,
    /// The blend starts from its view.
    last: CameraIndex,
    /// Share of the last camera, 16.16 fixed point.
    blend: i32,
    blend_step: i32,
    /// The share of the last camera in the view.
    last_share: f32,
    /// The view shown.
    view: CameraPose,
    watched: Vec<Watched>,
    /// A cutscene of a quest played on the last frame.
    was_in_scene: bool,
    /// The next change of camera is a cut (`FLAG_CUT_ONCE`).
    cut_once: bool,
    /// Walls end the recorded camera (`FLAG_10`).
    walls_end: bool,
    /// The recorded camera's last view and the frames it can be held.
    held: CameraPose,
    held_frames: u32,
    /// Shakes that began in the last frame, for the gamepad.
    shakes: Vec<Pulse>,
    /// Two more, while the player is in the attack of a DUAL ultimate.
    screens: Option<Box<Screens>>,
    /// This is one of those.
    is_screen: bool,
}

/// One side of a split picture: whom it shows, from where, and whether the
/// others are hidden.
pub(crate) type SideView = (usize, CameraPose, bool);

/// The cameras behind the two who attack in a DUAL ultimate, for the split
/// picture (`CameraManager::StartVersus`, 0x1400b8e90).
#[derive(Debug, Clone)]
struct Screens {
    /// Who began it and the ally.
    fighters: [usize; 2],
    cameras: [CameraSystem; 2],
}

impl CameraSystem {
    pub fn new(options: CameraOptions) -> Self {
        let default = DefaultCamera::new(CameraParams::STAND_IN);
        let mut system = Self {
            view: default.pose(),
            scouter: ScouterCamera::new(default.stick_rate),
            default,
            params: CameraParams::STAND_IN,
            local: LocalCamera::new(CameraParams::STAND_IN),
            current: CameraIndex::Default,
            last: CameraIndex::Default,
            motion: MotionCamera::default(),
            blend: 0,
            blend_step: 0,
            last_share: 0.0,
            watched: Vec::new(),
            was_in_scene: false,
            cut_once: false,
            walls_end: false,
            held: CameraPose::default(),
            held_frames: 0,
            shakes: Vec::new(),
            screens: None,
            is_screen: false,
        };
        system.set_options(options);
        system
    }

    /// Turns the camera with these options from now on.
    pub fn set_options(&mut self, options: CameraOptions) {
        let rate = STICK_RATES[usize::from(options.speed.clamp(1, 10)) - 1];
        let sign = |invert| if invert { -rate } else { rate };
        let stick_rate = (sign(options.invert_x), sign(options.invert_y));
        self.default.stick_rate = stick_rate;
        self.scouter.stick_rate = stick_rate;
    }

    /// Takes the first player's framing values and the stage's walls.
    pub fn set_stage(&mut self, params: CameraParams, stage: Arc<CameraStage>) {
        self.params = params;
        self.default.params = params;
        self.default.stage = Arc::clone(&stage);
        self.motion.stage = Arc::clone(&stage);
        self.local.set_stage(params, stage);
    }

    /// Takes the close views that moves bring on.
    pub fn set_scenes(&mut self, scenes: Arc<CameraScenes>) {
        self.default.scenes = scenes;
    }

    /// The view to show.
    pub fn pose(&self) -> CameraPose {
        self.view
    }

    /// The shakes that began with the last [`Self::update`]. The gamepad of
    /// whoever the camera follows shakes along (`CameraBase::vf04`).
    pub fn shakes(&self) -> &[Pulse] {
        &self.shakes
    }

    fn shake_pad(&mut self, kind: u16, seconds: f32) {
        let strength = match kind {
            kind::SHAKE_WEAK | kind::SHAKE_FAINT => WEAK,
            kind::SHAKE_MIDDLE => MIDDLE,
            kind::SHAKE_STRONG | kind::SHAKE_VIOLENT => STRONG,
            // `CameraLocal::ShakePad` leaves the sways out.
            _ if self.current == CameraIndex::Local => return,
            kind::SWAY_WEAK => WEAK,
            kind::SWAY_MIDDLE => MIDDLE,
            kind::SWAY_STRONG => STRONG,
            _ => return,
        };
        self.shakes.push(Pulse { strength, seconds });
    }

    /// `player`, the one the camera follows, if their move hides the other
    /// fighters: its type 0x0f function 0x28 does so while the recorded
    /// camera is on.
    pub fn alone(&self, world: &BattleWorld, player: usize) -> Option<usize> {
        let wants = world
            .fighters
            .get(player)
            .is_some_and(|f| f.mob_action.wants_to_be_alone());
        (wants && self.current == CameraIndex::Motion).then_some(player)
    }

    /// `player`, the one the camera follows, while the view is in their head:
    /// the body is not shown from half way into the scouter's view to half way
    /// out of it (`Mob::IsVisible`).
    pub fn inside(&self, player: usize) -> Option<usize> {
        let into = self.current == CameraIndex::Scouter && self.last_share < 0.5;
        let out_of = self.current == CameraIndex::Default
            && self.last == CameraIndex::Scouter
            && self.last_share > 0.5;
        (into || out_of).then_some(player)
    }

    /// Puts the cameras back behind the player at once.
    pub fn reset(&mut self, world: &BattleWorld) {
        self.default.reset(world);
        self.local.reset(world);
        self.motion.stop();
        if matches!(self.current, CameraIndex::Motion | CameraIndex::Scouter) {
            self.current = CameraIndex::Default;
        }
        self.last_share = 0.0;
        self.watched = Vec::new();
        for f in &world.fighters {
            // What runs already does not start again.
            self.watched.push(Watched {
                starts: f.mob_action.starts(),
                last_frame: f.mob_action.raw_frame(),
                ..Watched::default()
            });
        }
        self.screens = None;
        self.cut_once = false;
        self.walls_end = false;
        self.held_frames = 0;
        self.shakes.clear();
        self.blend = 0;
        self.view = self.camera_pose(self.current);
    }

    /// `SetCamera` and `BlendTo`: changes to another camera within some
    /// frames, or at once.
    pub fn set_camera(&mut self, camera: CameraIndex, frames: u32) {
        if self.current == camera {
            return;
        }
        let frames = if std::mem::take(&mut self.cut_once) {
            0
        } else {
            frames
        };
        match self.current {
            CameraIndex::Default => {
                self.default.effects.stop_all();
                self.default.scene.stop();
                self.default.tracks.reset();
            }
            CameraIndex::Local | CameraIndex::Scouter => {}
            CameraIndex::Motion => {
                self.motion.stop();
                self.walls_end = false;
            }
        }
        self.last = self.current;
        self.current = camera;
        let from = self.camera_pose(self.last);
        if camera == CameraIndex::Scouter {
            self.scouter.look_from(&from);
        }
        if frames == 0 {
            self.blend = 0;
            return;
        }
        self.blend = 0x10000;
        self.blend_step = 0x10000 / frames as i32;
        match camera {
            CameraIndex::Default => self.default.look_from(&from),
            CameraIndex::Local => self.local.look_from(&from),
            CameraIndex::Scouter => {}
            // Its recording says where it goes.
            CameraIndex::Motion => {}
        }
    }

    /// `Update`: one 60 Hz frame. The camera gets no input during a blend.
    pub fn update(&mut self, world: &BattleWorld, stick: &CameraStick) {
        let player = world.fighters.get(world.player_index);
        let form = player.and_then(|f| f.form_chara()?.camera);
        self.default.params = form.unwrap_or(self.params);
        let in_scene = world.is_in_scene();
        if std::mem::replace(&mut self.was_in_scene, in_scene) && !in_scene {
            // A cut in a recording of the game, straight to the player.
            self.reset(world);
        }
        self.shakes.clear();
        self.watch_actions(world);
        self.watch_hits(world);
        self.watch_scouter(world);
        if world.demo.as_ref().is_some_and(Demo::is_white) {
            self.default.leave_fight(world);
        }
        if world.demo.as_ref().is_some_and(Demo::places) {
            self.motion.stop();
            self.current = CameraIndex::Default;
            self.blend = 0;
            self.default.show_result(world);
        }
        let blending = self.blend != 0;
        match self.current {
            CameraIndex::Default => {
                let stick = if blending {
                    CameraStick::default()
                } else {
                    *stick
                };
                self.default.set_blending(blending);
                self.default.update(world, &stick);
            }
            CameraIndex::Scouter => {
                let stick = if blending {
                    CameraStick::default()
                } else {
                    *stick
                };
                self.scouter.update(world, &stick);
            }
            CameraIndex::Local => {
                self.local.set_blending(blending);
                self.local.update(world);
            }
            CameraIndex::Motion => {
                if self.motion.update(world, self.walls_end) {
                    self.held = self.motion.pose();
                    self.held_frames = HELD_FRAMES + 1;
                }
                self.leave_entrance(world);
                if !self.motion.is_playing() {
                    self.set_camera(CameraIndex::Default, BLEND_FRAMES);
                }
            }
        }
        let share = self.blend as f32 / 65536.0;
        self.last_share = share;
        self.view = interpolate(
            &self.camera_pose(self.current),
            &self.camera_pose(self.last),
            share,
        );
        self.blend = (self.blend - self.blend_step).max(0);
        self.held_frames = self.held_frames.saturating_sub(1);
        self.update_screens(world);
    }

    fn update_screens(&mut self, world: &BattleWorld) {
        if self.is_screen {
            return;
        }
        let dual = world.dual_attack_of(world.player_index);
        let dual = dual.filter(|d| d.stage == Stage::Attack);
        let Some(fighters) = dual.and_then(|d| Some([d.owner, d.partner?])) else {
            self.screens = None;
            return;
        };
        if self.screens.as_ref().is_none_or(|s| s.fighters != fighters) {
            let cameras = fighters.map(|fighter| {
                let mut camera = self.clone();
                camera.is_screen = true;
                camera.set_camera(CameraIndex::Default, 0);
                camera.reset(&world.seen_by(fighter));
                // Their actions may have begun in this tick: all of it counts.
                camera.watched.clear();
                camera
            });
            self.screens = Some(Box::new(Screens { fighters, cameras }));
        }
        let Some(screens) = &mut self.screens else {
            return;
        };
        for (camera, fighter) in screens.cameras.iter_mut().zip(fighters) {
            camera.update(&world.seen_by(fighter), &CameraStick::default());
        }
    }

    /// The split picture, while the action of `player` has one.
    pub(crate) fn split(
        &self,
        world: &BattleWorld,
        player: usize,
    ) -> Option<(PictureSplit, [SideView; 2])> {
        let screens = self.screens.as_ref()?;
        let split = world.fighters.get(player)?.mob_action.splits_picture()?;
        let sides = std::array::from_fn(|i| {
            let (fighter, camera) = (screens.fighters[i], &screens.cameras[i]);
            let pose = moved_aside(&camera.view, split.offsets[i]);
            (fighter, pose, camera.alone(world, fighter).is_some())
        });
        Some((split, sides))
    }

    /// `FLAG_LEAVE_DEFAULT` of `AddViews`: towards the end of the intro, the
    /// recorded camera goes over to the usual one, faster and faster.
    fn leave_entrance(&mut self, world: &BattleWorld) {
        let tick = world.demo.as_ref().and_then(Demo::intro_tick);
        let Some(gone) = tick.and_then(|tick| tick.checked_sub(VIEW_LEAVES)) else {
            return;
        };
        if gone == 0 {
            self.default.reset(world);
        }
        self.default.update(world, &CameraStick::default());
        let share = ((gone + 1) as f32 / VIEW_LEAVE_TICKS as f32).min(1.0);
        let share = share * share * share;
        let (from, to) = (self.motion.pose(), self.default.pose());
        self.motion.move_to(
            from.position.lerp(to.position, share),
            from.interest.lerp(to.interest, share),
        );
    }

    /// Changes to the scouter's view and back (`Mob::Func0D7030` and
    /// `Func0D6F70`). A recorded camera ends first.
    fn watch_scouter(&mut self, world: &BattleWorld) {
        let player = world.fighters.get(world.player_index);
        let is_open = player.is_some_and(|f| f.scouter.is_open());
        match self.current {
            CameraIndex::Default if is_open => {
                self.set_camera(CameraIndex::Scouter, SCOUTER_FRAMES);
            }
            CameraIndex::Scouter if !is_open => {
                self.set_camera(CameraIndex::Default, SCOUTER_FRAMES);
            }
            _ => {}
        }
    }

    /// Starts and stops the camera items of the fighters' actions.
    fn watch_actions(&mut self, world: &BattleWorld) {
        self.watched
            .resize_with(world.fighters.len(), Watched::default);
        for (i, mob) in world.fighters.iter().enumerate() {
            let action = &mob.mob_action;
            let is_player = i == world.player_index;
            let is_new = self.watched[i].starts != action.starts();
            if !is_new && self.watched[i].last_frame == action.raw_frame() {
                continue;
            }
            let before = std::mem::take(&mut self.watched[i].items);
            if is_new && is_player {
                // `MobAction::Reset`: also reset tracks if an earlier item of
                // this action started non-`STAY` tracks whose own span ended
                // before the action did (e.g. `THROW_BEHIND` on `GOK[352]`).
                if std::mem::take(&mut self.watched[i].started_tracks) {
                    self.reset_tracks();
                }
                for item in &before {
                    if item.flags & camera_flags::TRACKS != 0 {
                        self.reset_tracks();
                    }
                    self.stop_item(item, i);
                }
            } else if is_new {
                self.watched[i].started_tracks = false;
            }
            self.watched[i].starts = action.starts();
            self.watched[i].last_frame = action.raw_frame();
            let Some(entry) = action.entry() else {
                continue;
            };
            let from = if is_new { -1 } else { action.prev_frame() };
            for item in entry.cameras() {
                let trigger = action.trigger_from(from, action.raw_frame(), &item.hdr);
                if !trigger.is_active() {
                    continue;
                }
                self.watched[i].items.push(*item);
                // Each of the two screens only follows its own fighter.
                let is_for_all = item.flags & camera_flags::EVERYONE != 0 && !self.is_screen;
                if !is_player && !is_for_all {
                    continue;
                }
                match trigger {
                    Trigger::Enter => self.start_item(item, i, world, action.raw_frame()),
                    Trigger::Exit | Trigger::EnterAndExit => {
                        self.stop_item(item, i);
                        // `CameraManager::PlayOn`.
                        if item.flags & camera_flags::CUT_AT_END != 0
                            && self.current == CameraIndex::Motion
                            && self.motion.subject() == i
                        {
                            self.set_camera(CameraIndex::Default, 0);
                        }
                    }
                    Trigger::Stay | Trigger::Inactive => {}
                }
            }
        }
    }

    /// Starts what the damage entries of this frame's hits ask for
    /// (`Mob::vf75`): shakes for both sides, close views for the attacker.
    fn watch_hits(&mut self, world: &BattleWorld) {
        for watched in &mut self.watched {
            watched.combo_rest = watched.combo_rest.saturating_sub(1);
            if watched.combo_rest == 0 {
                watched.combo = 0;
            }
        }
        for hit in &world.hits {
            if let Some(victim) = self.watched.get_mut(hit.victim) {
                victim.combo += 1;
                victim.combo_rest = COMBO_FRAMES;
            }
            let Some(damage) = world.hit_damage(hit) else {
                continue;
            };
            let Ok(kind) = u16::try_from(damage.camera_kind) else {
                continue;
            };
            let attacks = hit.attacker == world.player_index;
            let shown = match kind {
                kind::SHAKE_WEAK
                | kind::SHAKE_MIDDLE
                | kind::SHAKE_STRONG
                | kind::SHAKE_FAINT
                | kind::SHAKE_VIOLENT
                | kind::HIT => attacks || hit.victim == world.player_index,
                kind::FIXED | kind::THROW | kind::BACK => attacks,
                _ => false,
            };
            if !shown {
                continue;
            }
            // `GetShakeTime`.
            let frames = f32::from(damage.camera_frames) - f32::from(damage.hit_stop);
            let seconds = frames.max(1.0) * FIXED_DT - 0.001;
            self.shake_pad(kind, seconds);
            if self.current != CameraIndex::Default {
                continue;
            }
            let struck = Struck {
                victim: hit.victim,
                direction: hit.direction,
            };
            self.default
                .start_effect(kind, seconds, 0, world, Some(Origin::Hit(struck)));
        }
    }

    /// `StartEvent`. `frame` is the action's, 16.16 fixed point.
    fn start_item(&mut self, item: &BacCamera, index: usize, world: &BattleWorld, frame: i32) {
        let target = world.lock_target_of(index);
        if item.flags & camera_flags::COMBO != 0
            && target.is_some_and(|t| self.watched[t].combo < COMBO_HITS)
        {
            return;
        }
        if item.flags & camera_flags::CUT != 0 {
            self.cut_once = true;
        }
        let seconds = (f32::from(item.hdr.duration as u16) + 1.0) * FIXED_DT;
        self.shake_pad(item.kind, seconds);
        match (self.current, item.kind) {
            // Moves only shake the pad.
            (CameraIndex::Local, _) => return,
            (
                _,
                kind::MOTION_CMN | kind::MOTION_CHARA | kind::MOTION_SKILL | kind::MOTION_EVENT,
            ) => {
                let subject = target
                    .filter(|_| item.flags & camera_flags::AT_TARGET != 0)
                    .unwrap_or(index);
                self.walls_end |= !matches!(item.kind, kind::MOTION_CMN | kind::MOTION_EVENT);
                let fighter = &world.fighters[index];
                let action = &fighter.mob_action;
                // All in a DUAL ultimate use the skill of the one who began it.
                let bac = if fighter.state.id.is_dual() {
                    action.active_bac()
                } else {
                    action.bac()
                };
                let clip = bac.camera_bank(item.kind, action.active_skill_slot());
                let own_camera = item.kind == kind::MOTION_SKILL
                    && usize::try_from(action.active_skill_slot())
                        .ok()
                        .and_then(|slot| bac.skill_info.get(slot)?.as_ref())
                        .is_some_and(|skill| skill.own_camera);
                if let Some(clip) = clip.and_then(|b| b.clip(item.ean_index)) {
                    let is_scene = item.kind == kind::MOTION_EVENT;
                    let blend = subject != world.player_index && !is_scene
                        || item.flags & camera_flags::BLEND != 0;
                    if self.current == CameraIndex::Motion && !self.motion.is_playing() {
                        self.set_camera(CameraIndex::Default, BLEND_FRAMES);
                    }
                    let walls_end = self.walls_end;
                    self.motion.start(clip, item, subject, own_camera, world);
                    self.set_camera(CameraIndex::Motion, if blend { BLEND_FRAMES } else { 0 });
                    self.walls_end = walls_end;
                }
            }
            (current, _) => {
                let held = (self.held_frames > 0).then_some(Origin::Held(self.held));
                if item.kind == kind::FIXED && held.is_some() {
                    self.blend = 0;
                }
                if current == CameraIndex::Default {
                    self.default
                        .start_effect(item.kind, seconds, item.flags, world, held);
                }
            }
        }
        // The game takes the start frame off the fixed point frame as it is,
        // so only the items of an action's first frame have no end here; for
        // the others it never comes, but walls end them.
        if item.flags & camera_flags::TRACKS != 0 {
            if index == world.player_index {
                self.watched[index].started_tracks = item.flags & camera_flags::STAY == 0;
            }
            let start = i32::from(item.hdr.start_time as u16);
            let frames = if start == 0 { 0 } else { frame - start };
            self.tracks()
                .start(item, u32::try_from(frames).unwrap_or(0));
        }
    }

    /// `CameraSystem::Play`: the end of a camera item.
    fn stop_item(&mut self, item: &BacCamera, index: usize) {
        if item.flags & camera_flags::STAY != 0 {
            return;
        }
        match item.kind {
            kind::MOTION_CMN | kind::MOTION_CHARA => {
                let shown = self.motion.subject() == index;
                if shown || item.flags & camera_flags::AT_TARGET != 0 {
                    self.motion.stop();
                }
            }
            kind::THROW | kind::THROW_BEHIND => {
                if item.flags & camera_flags::TRACKS != 0 {
                    if let Some(w) = self.watched.get_mut(index) {
                        w.started_tracks = false;
                    }
                    self.reset_tracks();
                }
            }
            kind::MOTION_SKILL | kind::MOTION_EVENT | kind::HIT | kind::BACK | 11 | 16 => {}
            _ => {
                if self.current == CameraIndex::Default {
                    for kind in [kind::THROW, kind::THROW_BEHIND, item.kind] {
                        self.default.effects.stop(kind);
                    }
                }
                if item.flags & camera_flags::TRACKS != 0 {
                    if let Some(w) = self.watched.get_mut(index) {
                        w.started_tracks = false;
                    }
                    self.reset_tracks();
                }
            }
        }
    }

    /// The tracks of the camera in use. `CameraLocal` never gets any.
    fn tracks(&mut self) -> &mut CameraTracks {
        match self.current {
            CameraIndex::Motion => &mut self.motion.tracks,
            CameraIndex::Default | CameraIndex::Local | CameraIndex::Scouter => {
                &mut self.default.tracks
            }
        }
    }

    fn reset_tracks(&mut self) {
        match self.current {
            CameraIndex::Motion => self.motion.tracks.reset(),
            CameraIndex::Default | CameraIndex::Local | CameraIndex::Scouter => {
                self.default.reset_tracks();
            }
        }
    }

    fn camera_pose(&self, camera: CameraIndex) -> CameraPose {
        match camera {
            CameraIndex::Default => self.default.pose(),
            CameraIndex::Scouter => self.scouter.pose(),
            CameraIndex::Local => self.local.pose(),
            CameraIndex::Motion => self.motion.pose(),
        }
    }
}

/// `MoveCamera`: the view from a place farther to the right and up.
fn moved_aside(view: &CameraPose, [x, y]: [f32; 2]) -> CameraPose {
    let way = (view.interest - view.position).normalize_or_zero();
    let side = way.cross(glam::Vec3::NEG_Y);
    let by = side * x + way.cross(side) * y;
    CameraPose {
        position: view.position + by,
        interest: view.interest + by,
        ..*view
    }
}

/// `EmCamera::Interpolate`: blends the direction and the distance to the
/// interest on their own, so that the view does not pass through it.
pub fn interpolate(a: &CameraPose, b: &CameraPose, t: f32) -> CameraPose {
    if t <= 0.0 {
        return *a;
    }
    if t >= 1.0 {
        return *b;
    }
    let position = a.position.lerp(b.position, t);
    let (way_a, way_b) = (a.interest - a.position, b.interest - b.position);
    let (length_a, length_b) = (way_a.length(), way_b.length());
    let length = length_a + (length_b - length_a) * t;
    let dir = way_a
        .lerp(way_b, t)
        .try_normalize()
        .unwrap_or(glam::Vec3::NEG_Y);
    CameraPose {
        position,
        interest: position + dir * length,
        fov_y: a.fov_y + (b.fov_y - a.fov_y) * t,
        // The short way round.
        roll: a.roll + ((b.roll - a.roll + PI).rem_euclid(TAU) - PI) * t,
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::bac::BacTypeItems;
    use toki_formats::ean::KeyframeTrack;

    use super::*;
    use crate::camera_effects::tests::item;
    use crate::default_camera::tests::world;
    use crate::mob_action::slot;
    use crate::scenario::demo_bac_set;
    use crate::{CameraBank, CameraClip, PlayerInput};

    const NONE: CameraStick = CameraStick {
        stick: (0.0, 0.0),
        mouse: (0.0, 0.0),
    };

    fn started(w: &BattleWorld) -> CameraSystem {
        let mut c = CameraSystem::new(CameraOptions::default());
        c.reset(w);
        run(&mut c, w, &NONE, 120);
        c
    }

    fn run(c: &mut CameraSystem, w: &BattleWorld, stick: &CameraStick, frames: usize) {
        for _ in 0..frames {
            c.update(w, stick);
        }
    }

    #[test]
    fn blends_to_the_next_camera() {
        let w = world();
        let mut c = started(&w);
        for camera in [CameraIndex::Local, CameraIndex::Default] {
            let before = c.pose();
            c.set_camera(camera, BLEND_FRAMES);
            // The first frame still shows the last view.
            run(&mut c, &w, &NONE, 1);
            assert_eq!(c.pose(), before);
            let mut frames = 1;
            while c.blend > 0 {
                run(&mut c, &w, &NONE, 1);
                frames += 1;
            }
            assert_eq!(frames, 16);
            run(&mut c, &w, &NONE, 1);
            assert_eq!(c.pose(), c.camera_pose(camera));
        }
    }

    #[test]
    fn the_scouter_takes_the_view_into_the_head_and_back() {
        use crate::input::pad;
        let mut w = world();
        let mut c = started(&w);
        let mut run = |buttons, frames| {
            for _ in 0..frames {
                let input = PlayerInput {
                    buttons,
                    ..PlayerInput::default()
                };
                w.step(&[input, PlayerInput::default()]);
                c.update(&w, &NONE);
            }
            (c.current, c.inside(0), c.pose())
        };
        assert_eq!(run(0, 5).1, None);
        assert_eq!(run(pad::DPAD_LEFT, 4).1, None);
        assert_eq!(run(0, 1).1, Some(0));
        let (camera, inside, pose) = run(0, 20);
        assert_eq!((camera, inside), (CameraIndex::Scouter, Some(0)));
        assert!((pose.fov_y.to_degrees() - 30.0).abs() < 1e-3);
        let (camera, inside, _) = run(pad::DPAD_LEFT, 1);
        assert_eq!((camera, inside), (CameraIndex::Default, Some(0)));
        assert_eq!(run(0, 20).1, None);
    }

    #[test]
    fn cut_takes_one_frame() {
        let w = world();
        let mut c = started(&w);
        c.set_camera(CameraIndex::Local, 0);
        run(&mut c, &w, &NONE, 1);
        assert_eq!(c.pose(), c.local.pose());
    }

    #[test]
    fn stick_does_nothing_during_a_blend() {
        let mut w = world();
        w.fighters[0].lock_on = None;
        let right = CameraStick {
            stick: (1.0, 0.0),
            ..NONE
        };
        let mut c = started(&w);
        c.set_camera(CameraIndex::Local, 0);
        run(&mut c, &w, &NONE, 1);
        c.set_camera(CameraIndex::Default, BLEND_FRAMES);
        let mut still = c.clone();
        run(&mut c, &w, &right, 16);
        run(&mut still, &w, &NONE, 16);
        assert_eq!(c.pose(), still.pose());
        run(&mut c, &w, &right, 16);
        run(&mut still, &w, &NONE, 16);
        assert_ne!(c.pose(), still.pose());
    }

    #[test]
    fn options_scale_and_invert_the_stick() {
        let rate = |speed, invert_x| {
            CameraSystem::new(CameraOptions {
                speed,
                invert_x,
                invert_y: false,
            })
            .default
            .stick_rate
        };
        assert_eq!(rate(5, false), (1.0, 1.0));
        assert_eq!(rate(10, true), (-2.2, 2.2));
        assert_eq!(rate(0, false), (0.2, 0.2));
    }

    /// The training arena with one action, 40, that has these camera items.
    fn world_with(items: Vec<BacCamera>) -> BattleWorld {
        let mut set = demo_bac_set();
        let slot = set.slots[slot::CHARA].as_mut().unwrap();
        let mut entry = slot.entries[0].clone();
        entry.types.push(BacTypeItems::Camera(items));
        if slot.entries.len() < 41 {
            slot.entries.resize(41, entry.clone());
        }
        slot.entries[40] = entry;
        // From 3 m ahead of the fighter back at it, a metre up, with a roll.
        let still = |v: [f32; 4]| KeyframeTrack {
            frames: vec![0],
            values: vec![v],
        };
        let clip = CameraClip {
            frame_count: 30,
            position: still([0.0, 1.0, -3.0, 1.0]),
            interest: still([0.0, 1.0, 0.0, 1.0]),
            roll_fov: still([0.1, 0.5, 0.0, 0.0]),
        };
        set.cmn_cameras = Some(CameraBank {
            clips: vec![Some(Arc::new(clip))],
        });
        let mut w = world();
        let set = Arc::new(set);
        for f in &mut w.fighters {
            f.set_bac(Arc::clone(&set));
        }
        w
    }

    fn step(c: &mut CameraSystem, w: &mut BattleWorld, frames: usize) {
        for _ in 0..frames {
            w.step(&[PlayerInput::default(); 2]);
            c.update(w, &NONE);
        }
    }

    #[test]
    fn recorded_camera_shows_the_move_and_goes_back() {
        let mut w = world_with(vec![item(kind::MOTION_CMN)]);
        let mut c = started(&w);
        w.fighters[0].enter_skill(40, &Default::default());
        step(&mut c, &mut w, 2);
        assert_eq!(c.current, CameraIndex::Motion);
        let (pose, player) = (c.pose(), &w.fighters[0]);
        let ahead = pose.position - pose.interest;
        assert!(ahead.distance(player.facing * 3.0) < 1e-3, "{ahead}");
        assert!(
            pose.interest
                .distance(player.camera_bone(0) + glam::Vec3::Y)
                < 1e-3
        );
        assert!((pose.roll - 0.1).abs() < 1e-6 && (pose.fov_y - 0.5).abs() < 1e-6);
        step(&mut c, &mut w, 12);
        assert_eq!(c.current, CameraIndex::Default);
        step(&mut c, &mut w, 60);
        assert_eq!((c.blend, c.current), (0, CameraIndex::Default));
        assert!(c.pose().roll.abs() < 1e-3);
    }

    #[test]
    fn a_move_hides_the_others_while_its_camera_runs() {
        use toki_formats::bac::BacFunction;
        let mut w = world_with(vec![item(kind::MOTION_CMN)]);
        let mut set = crate::BacSet::clone(w.fighters[0].mob_action.bac());
        let chara = set.slots[slot::CHARA].as_mut().unwrap();
        let mut hdr = item(kind::MOTION_CMN).hdr;
        hdr.duration = 60;
        chara.entries[40]
            .types
            .push(BacTypeItems::Function(vec![BacFunction {
                hdr,
                func_type: crate::mob_action::functions::ALONE,
                unk0a: 0,
                params: [0.0; 5],
            }]));
        w.fighters[0].set_bac(Arc::new(set));
        let mut c = started(&w);
        assert_eq!(c.alone(&w, 0), None);
        w.fighters[0].enter_skill(40, &Default::default());
        step(&mut c, &mut w, 3);
        assert_eq!(c.alone(&w, 0), Some(0));
        assert_eq!(c.alone(&w, 1), None);
        // The function goes on for longer than the camera.
        step(&mut c, &mut w, 20);
        assert!(w.fighters[0].mob_action.wants_to_be_alone());
        assert_eq!(c.alone(&w, 0), None);
    }

    #[test]
    fn a_side_of_a_split_picture_moves_right_and_up() {
        let view = CameraPose {
            position: glam::Vec3::new(0.0, 1.0, 0.0),
            interest: glam::Vec3::new(0.0, 1.0, 5.0),
            ..CameraPose::default()
        };
        let moved = moved_aside(&view, [0.5, 0.25]);
        assert!(moved.position.distance(glam::Vec3::new(0.5, 1.25, 0.0)) < 1e-6);
        assert!(moved.interest.distance(glam::Vec3::new(0.5, 1.25, 5.0)) < 1e-6);
    }

    #[test]
    fn rivals_move_shows_nothing_unless_it_is_for_everyone() {
        for (flags, camera) in [
            (0, CameraIndex::Default),
            (camera_flags::EVERYONE, CameraIndex::Motion),
        ] {
            let mut i = item(kind::MOTION_CMN);
            i.flags = flags;
            let mut w = world_with(vec![i]);
            let mut c = started(&w);
            w.fighters[1].enter_skill(40, &Default::default());
            step(&mut c, &mut w, 2);
            assert_eq!(c.current, camera);
        }
    }

    #[test]
    fn shakes_of_moves_reach_the_gamepad_once_from_every_camera() {
        for camera in [CameraIndex::Default, CameraIndex::Local] {
            let sway = item(kind::SWAY_WEAK);
            let mut w = world_with(vec![item(kind::SHAKE_VIOLENT), sway, item(kind::BACK)]);
            let mut c = started(&w);
            c.set_camera(camera, 0);
            w.fighters[0].enter_skill(40, &Default::default());
            let mut shakes = Vec::new();
            for _ in 0..30 {
                step(&mut c, &mut w, 1);
                shakes.extend_from_slice(c.shakes());
            }
            let seconds = 11.0 * FIXED_DT;
            let pulse = |strength| Pulse { strength, seconds };
            let all = [pulse(STRONG), pulse(WEAK)];
            let count = if camera == CameraIndex::Local { 1 } else { 2 };
            assert_eq!(shakes, all[..count]);
        }
    }

    #[test]
    fn moves_do_not_change_the_shared_camera() {
        let mut w = world_with(vec![item(kind::MOTION_CMN)]);
        let mut c = started(&w);
        c.set_camera(CameraIndex::Local, 0);
        w.fighters[0].enter_skill(40, &Default::default());
        step(&mut c, &mut w, 3);
        assert_eq!(c.current, CameraIndex::Local);
    }

    #[test]
    fn a_new_action_ends_the_effects_of_the_last() {
        for flags in [0, camera_flags::STAY] {
            let mut i = item(kind::ABOVE);
            i.flags = flags;
            let mut w = world_with(vec![i]);
            let mut c = started(&w);
            w.fighters[0].enter_skill(40, &Default::default());
            step(&mut c, &mut w, 3);
            assert!(c.default.effects.is_running(kind::ABOVE));
            w.fighters[0].enter_skill(0, &Default::default());
            step(&mut c, &mut w, 1);
            let stays = flags == camera_flags::STAY;
            assert_eq!(c.default.effects.is_running(kind::ABOVE), stays);
        }
    }

    #[test]
    fn view_after_a_recorded_camera_holds_its_last_picture() {
        let mut hold = item(kind::FIXED);
        hold.hdr.start_time = 8;
        hold.hdr.duration = 12;
        let mut motion = item(kind::MOTION_CMN);
        motion.hdr.duration = 6;
        let mut w = world_with(vec![motion, hold]);
        let mut c = started(&w);
        w.fighters[0].enter_skill(40, &Default::default());
        step(&mut c, &mut w, 5);
        let shown = c.pose();
        step(&mut c, &mut w, 7);
        assert_eq!(c.current, CameraIndex::Default);
        assert!(c.pose().position.distance(shown.position) < 0.3);
        assert!((c.pose().roll - shown.roll).abs() < 1e-6);
    }

    #[test]
    fn hlhlh_final_hit_fov_track_resets_after_action_finishes() {
        // Models `GOK_PLAYER.bac[352]` (final hit of HLHLH):
        // - cam 0+35  kind=13 flags=0x80 (orbit -12)
        // - cam 35+24 kind=12 flags=0x82 blend=60
        // - cam 59+25 kind=13 flags=0x82 (fov +30 over 100f)
        // - cam 84+15 kind=11 flags=0x02
        let mut c0 = item(kind::THROW_BEHIND);
        c0.hdr.start_time = 0;
        c0.hdr.duration = 35;
        c0.flags = camera_flags::TRACKS;
        c0.track_values[3] = -12.0;

        let mut c1 = item(kind::ABOVE);
        c1.hdr.start_time = 35;
        c1.hdr.duration = 24;
        c1.flags = camera_flags::TRACKS | camera_flags::CUT_AT_END;
        c1.blend_frames = 60;
        c1.track_values[0] = 35.0;

        let mut c2 = item(kind::THROW_BEHIND);
        c2.hdr.start_time = 59;
        c2.hdr.duration = 25;
        c2.flags = camera_flags::TRACKS | camera_flags::CUT_AT_END;
        c2.track_values[3] = 30.0;
        c2.track_values[7] = 30.0;
        c2.track_frames[3] = 30;
        c2.track_frames[7] = 100;

        let mut c3 = item(11);
        c3.hdr.start_time = 84;
        c3.hdr.duration = 15;
        c3.flags = camera_flags::CUT_AT_END;

        let mut set = demo_bac_set();
        let slot = set.slots[slot::CHARA].as_mut().unwrap();
        let mut entry = slot.entries[0].clone();
        // Make action 40 last 120 frames so all 4 cameras end before the action does.
        entry.types.clear();
        entry.types.push(BacTypeItems::Animation(vec![
            toki_formats::bac::BacAnimation {
                hdr: toki_formats::bac::BacItemHeader {
                    start_time: 0,
                    duration: 1,
                    unk04: 0,
                    cond_flags: 0,
                },
                ean_type: 0,
                ean_index: 0,
                frame_start: 0,
                frame_end: 120,
                frame_loop: -1,
                unk16: 0,
                speed: 1.0,
                blend_weight: 0.0,
                blend_time: 0.0,
                flags: 0,
            },
        ]));
        entry.types.push(BacTypeItems::Camera(vec![c0, c1, c2, c3]));
        if slot.entries.len() < 41 {
            slot.entries.resize(41, entry.clone());
        }
        slot.entries[40] = entry;
        let mut w = world();
        let set = Arc::new(set);
        for f in &mut w.fighters {
            f.set_bac(Arc::clone(&set));
        }

        let mut c = started(&w);
        let base_fov = c.pose().fov_y;
        w.fighters[0].enter_skill(40, &Default::default());

        // Advance to frame 75 (inside cam 59+25): FOV should have widened.
        step(&mut c, &mut w, 75);
        let widened_fov = c.pose().fov_y;
        assert!(
            widened_fov > base_fov + 2.0f32.to_radians(),
            "expected FOV to widen during HLHLH final hit: base={base_fov}, widened={widened_fov}"
        );

        // Freeze attacker in hitstop for 40 frames at frame 83: FOV must hold steady.
        step(&mut c, &mut w, 8);
        w.fighters[0].damage.raise_hitstop(40.0);
        step(&mut c, &mut w, 1);
        let frozen_fov = c.pose().fov_y;
        step(&mut c, &mut w, 39);
        assert!(
            (c.pose().fov_y - frozen_fov).abs() < 1e-4,
            "FOV track should pause during hitstop: {frozen_fov} vs {}",
            c.pose().fov_y
        );

        // Finish action 40 (past cam 59+25's exit at frame 84, through cam 84+15
        // and past frame 120 back to idle). After cam 59+25 ends at frame 84,
        // FOV must neither keep zooming out nor snap abruptly in a single frame.
        let mut prev_fov = c.pose().fov_y;
        let mut max_jump = 0.0f32;
        for _ in 0..120 {
            step(&mut c, &mut w, 1);
            let now_fov = c.pose().fov_y;
            assert!(
                now_fov <= frozen_fov + 0.5f32.to_radians(),
                "FOV must not keep zooming out after cam 59+25 ends: frozen={frozen_fov}, now={now_fov}"
            );
            max_jump = max_jump.max((now_fov - prev_fov).abs());
            prev_fov = now_fov;
        }
        assert!(
            max_jump < 2.0f32.to_radians(),
            "FOV should ease back smoothly without snapping: max single-frame jump = {:.2} deg",
            max_jump.to_degrees()
        );
        assert!(
            (c.pose().fov_y - base_fov).abs() < 0.5f32.to_radians(),
            "FOV must reset after HLHLH final hit finishes: base={base_fov}, final={}",
            c.pose().fov_y
        );
    }
}
