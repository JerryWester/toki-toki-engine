//! The battle cameras of one screen and the change from one to another.
//!
//! Ported from the decomp's `CameraSystem` (`src/DBXV2/Game/Battle/
//! CameraSystem.cpp`), with the two of its ten cameras that exist here. Only
//! the camera in use is updated; the one before keeps its last view, from
//! which the picture blends over. Like the cameras it is presentation only.
//!
//! Not ported: a move's camera actions (`Play`, `StartEvent`), the return
//! from a camera that ends (`m_return20`), the extra views of `AddViews`,
//! and the flags that change how a blend starts.

use std::sync::Arc;

use crate::BattleWorld;
use crate::default_camera::{
    CameraParams, CameraPose, CameraStage, CameraStick, DefaultCamera, LocalCamera,
};

/// Frames the game usually takes to go from one camera to another.
pub const BLEND_FRAMES: u32 = 15;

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
    /// `CameraLocal`: two players on one screen.
    Local,
}

/// `CameraSystem`.
#[derive(Debug, Clone)]
pub struct CameraSystem {
    default: DefaultCamera,
    local: LocalCamera,
    current: CameraIndex,
    /// The blend starts from its view.
    last: CameraIndex,
    /// Share of the last camera, 16.16 fixed point.
    blend: i32,
    blend_step: i32,
    /// The view shown.
    view: CameraPose,
}

impl CameraSystem {
    pub fn new(options: CameraOptions) -> Self {
        let mut default = DefaultCamera::new(CameraParams::STAND_IN);
        let rate = STICK_RATES[usize::from(options.speed.clamp(1, 10)) - 1];
        let sign = |invert| if invert { -rate } else { rate };
        default.stick_rate = (sign(options.invert_x), sign(options.invert_y));
        Self {
            view: default.pose(),
            default,
            local: LocalCamera::new(CameraParams::STAND_IN),
            current: CameraIndex::Default,
            last: CameraIndex::Default,
            blend: 0,
            blend_step: 0,
        }
    }

    /// Takes the first player's framing values and the stage's walls.
    pub fn set_stage(&mut self, params: CameraParams, stage: Arc<CameraStage>) {
        self.default.params = params;
        self.default.stage = Arc::clone(&stage);
        self.local.set_stage(params, stage);
    }

    /// The view to show.
    pub fn pose(&self) -> CameraPose {
        self.view
    }

    /// Puts the cameras back behind the player at once.
    pub fn reset(&mut self, world: &BattleWorld) {
        self.default.reset(world);
        self.local.reset(world);
        self.blend = 0;
        self.view = self.camera_pose(self.current);
    }

    /// `SetCamera` and `BlendTo`: changes to another camera within some
    /// frames, or at once.
    pub fn set_camera(&mut self, camera: CameraIndex, frames: u32) {
        if self.current == camera {
            return;
        }
        self.last = self.current;
        self.current = camera;
        if frames == 0 {
            self.blend = 0;
            return;
        }
        self.blend = 0x10000;
        self.blend_step = 0x10000 / frames as i32;
        let from = self.camera_pose(self.last);
        match camera {
            CameraIndex::Default => self.default.look_from(&from),
            CameraIndex::Local => self.local.look_from(&from),
        }
    }

    /// `Update`: one 60 Hz frame. The camera gets no input during a blend.
    pub fn update(&mut self, world: &BattleWorld, stick: &CameraStick) {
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
            CameraIndex::Local => {
                self.local.set_blending(blending);
                self.local.update(world);
            }
        }
        let share = self.blend as f32 / 65536.0;
        self.view = interpolate(
            &self.camera_pose(self.current),
            &self.camera_pose(self.last),
            share,
        );
        self.blend = (self.blend - self.blend_step).max(0);
    }

    fn camera_pose(&self, camera: CameraIndex) -> CameraPose {
        match camera {
            CameraIndex::Default => self.default.pose(),
            CameraIndex::Local => self.local.pose(),
        }
    }
}

/// `EmCamera::Interpolate`: blends the direction and the distance to the
/// interest on their own, so that the view does not pass through it.
fn interpolate(a: &CameraPose, b: &CameraPose, t: f32) -> CameraPose {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_camera::tests::world;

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
        w.lock_on_target = None;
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
}
