//! Keyboard and gamepad mapping to the sim's [`PlayerInput`].
//!
//! Only this module knows about physical devices. The sim sees quantized
//! [`PlayerInput`] values, so a remote player's input (later, over the
//! network) is indistinguishable from a local one.

use std::collections::HashSet;

use toki_sim::PlayerInput;
use toki_sim::input::buttons as btn;
use toki_sim::math::radians_to_bam16;
use winit::keyboard::KeyCode;

/// What the keyboard drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlMode {
    /// WASD flies the free camera (the original model-viewer behaviour).
    FreeCamera,
    /// WASD and the action keys drive player 1; the mouse still looks.
    Fighter,
}

impl ControlMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::FreeCamera => Self::Fighter,
            Self::Fighter => Self::FreeCamera,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FreeCamera => "free camera",
            Self::Fighter => "fighter",
        }
    }
}

/// Keyboard bindings in fighter mode. Placeholders, not XV2's PC defaults.
pub const KEY_BINDINGS: &[(KeyCode, u32)] = &[
    (KeyCode::KeyJ, btn::LIGHT),
    (KeyCode::KeyK, btn::HEAVY),
    (KeyCode::KeyL, btn::KIBLAST),
    // XV2's pad sets both the jump and ascend slots for one button.
    (KeyCode::Space, btn::JUMP | btn::ASCEND),
    (KeyCode::KeyC, btn::DASH),
    (KeyCode::ControlLeft, btn::DASH),
    (KeyCode::ShiftLeft, btn::BOOST_DASH),
    (KeyCode::KeyQ, btn::GUARD),
    (KeyCode::KeyE, btn::STEP),
    (KeyCode::KeyU, btn::SKILL_MOD),
    (KeyCode::KeyI, btn::ULT_MOD),
    (KeyCode::KeyF, btn::LOCK_ON),
    (KeyCode::KeyG, btn::SWITCH_TARGET),
];

/// Raw device state before quantization.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeviceState {
    pub buttons: u32,
    /// Stick `(x, y)`: `+x` right, `+y` forward, each in `[-1, 1]`.
    pub stick: (f32, f32),
}

impl DeviceState {
    /// Merges another device: buttons are OR-ed, the more tilted stick wins.
    pub fn merge(self, other: DeviceState) -> DeviceState {
        let tilt = |s: (f32, f32)| s.0 * s.0 + s.1 * s.1;
        DeviceState {
            buttons: self.buttons | other.buttons,
            stick: if tilt(other.stick) > tilt(self.stick) {
                other.stick
            } else {
                self.stick
            },
        }
    }

    /// Quantizes into the per-tick input, relative to the local camera yaw.
    pub fn to_player_input(self, camera_yaw_radians: f32) -> PlayerInput {
        PlayerInput {
            buttons: self.buttons & btn::PAD_MASK,
            stick_x: PlayerInput::quantize_axis(self.stick.0),
            stick_y: PlayerInput::quantize_axis(self.stick.1),
            camera_yaw: radians_to_bam16(camera_yaw_radians),
        }
    }
}

pub fn keyboard_state(keys: &HashSet<KeyCode>) -> DeviceState {
    let mut s = DeviceState::default();
    for &(key, bits) in KEY_BINDINGS {
        if keys.contains(&key) {
            s.buttons |= bits;
        }
    }
    let axis = |pos: KeyCode, neg: KeyCode| {
        keys.contains(&pos) as i32 as f32 - keys.contains(&neg) as i32 as f32
    };
    let (x, y) = (
        axis(KeyCode::KeyD, KeyCode::KeyA),
        axis(KeyCode::KeyW, KeyCode::KeyS),
    );
    let len = (x * x + y * y).sqrt();
    s.stick = if len > 1.0 {
        (x / len, y / len)
    } else {
        (x, y)
    };
    s
}

/// Gamepads through gilrs (XInput/WGI on Windows, IOKit on macOS, the
/// Gamepad API in browsers). Linux desktop builds skip gamepads so they do
/// not need libudev.
pub struct Gamepads {
    #[cfg(not(target_os = "linux"))]
    gilrs: Option<gilrs::Gilrs>,
}

impl Gamepads {
    pub fn new() -> Self {
        #[cfg(not(target_os = "linux"))]
        {
            let gilrs = match gilrs::Gilrs::new() {
                Ok(g) => Some(g),
                Err(err) => {
                    log::warn!("gamepad support unavailable: {err}");
                    None
                }
            };
            Self { gilrs }
        }
        #[cfg(target_os = "linux")]
        Self {}
    }

    /// Drains events and reads the first connected pad.
    ///
    /// Mapping (placeholder): X light, Y heavy, B ki blast, A jump/ascend,
    /// RT super modifier, LT ultimate modifier, LB guard, RB lock-on, right
    /// stick click switch target, left stick click boost dash, D-pad down
    /// descend, Select step.
    pub fn poll(&mut self) -> DeviceState {
        #[cfg(not(target_os = "linux"))]
        if let Some(gilrs) = &mut self.gilrs {
            use gilrs::{Axis, Button};
            while gilrs.next_event().is_some() {}
            let Some((_, pad)) = gilrs.gamepads().next() else {
                return DeviceState::default();
            };
            const MAP: &[(Button, u32)] = &[
                (Button::West, btn::LIGHT),
                (Button::North, btn::HEAVY),
                (Button::East, btn::KIBLAST),
                (Button::South, btn::JUMP | btn::ASCEND),
                (Button::RightTrigger2, btn::SKILL_MOD),
                (Button::LeftTrigger2, btn::ULT_MOD),
                (Button::LeftTrigger, btn::GUARD),
                (Button::RightTrigger, btn::LOCK_ON),
                (Button::RightThumb, btn::SWITCH_TARGET),
                (Button::LeftThumb, btn::BOOST_DASH),
                (Button::DPadDown, btn::DASH),
                (Button::Select, btn::STEP),
            ];
            let mut s = DeviceState::default();
            for &(b, bits) in MAP {
                if pad.is_pressed(b) {
                    s.buttons |= bits;
                }
            }
            let (x, y) = (pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY));
            const DEADZONE: f32 = 0.15;
            s.stick = if x * x + y * y < DEADZONE * DEADZONE {
                (0.0, 0.0)
            } else {
                (x, y)
            };
            return s;
        }
        DeviceState::default()
    }
}
