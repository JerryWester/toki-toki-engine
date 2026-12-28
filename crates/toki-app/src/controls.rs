//! Keyboard and gamepad mapping to the sim's [`PlayerInput`], and the
//! player's control settings.
//!
//! Two layers, both rebindable from a `controls.cfg` text file (see
//! `docs/CONTROLS.md`):
//!
//! - **Device to pad** (this module): keyboard keys and gamepad buttons set
//!   [`pad`] bits in [`PlayerInput`]. Local to this machine; a remote peer
//!   never needs to know about it.
//! - **Pad to game** ([`ButtonMap`] / [`toki_sim::PadLayout`], in the sim):
//!   which pad button is light attack, boost/step, the super menu and so on,
//!   including the left trigger's context rules. Part of match setup, so
//!   online both peers must use the same settings.

use std::collections::HashSet;
use std::sync::Arc;

use toki_sim::input::pad;
use toki_sim::math::radians_to_bam16;
use toki_sim::{ButtonMap, CameraOptions, FlickAssist, PadLayout, PlayerInput};
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

/// What the keyboard drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlMode {
    /// Debug view: WASD flies the free camera.
    FreeCamera,
    /// The battle camera follows player 1, whom WASD and the action keys
    /// drive. Mouse, arrows and right stick turn it without a lock-on.
    Fighter,
    /// The same with the camera of two players on one screen.
    SharedScreen,
}

impl ControlMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::FreeCamera => Self::Fighter,
            Self::Fighter => Self::SharedScreen,
            Self::SharedScreen => Self::FreeCamera,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FreeCamera => "free camera",
            Self::Fighter => "fighter",
            Self::SharedScreen => "fighter, shared screen camera",
        }
    }
}

/// A key of the keyboard or a button of the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Board(KeyCode),
    Mouse(MouseButton),
}

/// Default keys, each standing in for one pad button: XV2's own
/// (`s_default_scan_keys` in the decomp's `InputMgr.cpp`), except for the
/// stamina breaks. The game also has the mouse wheel for changing the target.
pub const DEFAULT_KEYS: &[(Key, u32)] = &[
    (Key::Mouse(MouseButton::Left), pad::WEST),    // light
    (Key::Mouse(MouseButton::Right), pad::NORTH),  // heavy
    (Key::Board(KeyCode::KeyQ), pad::EAST),        // ki blast
    (Key::Board(KeyCode::Space), pad::SOUTH),      // jump / ascend
    (Key::Board(KeyCode::KeyE), pad::LB),          // guard
    (Key::Board(KeyCode::AltLeft), pad::LS),       // descend
    (Key::Board(KeyCode::ShiftLeft), pad::EXTRA4), // boost (hold) / step (tap)
    (Key::Mouse(MouseButton::Middle), pad::RB),    // lock on
    (Key::Board(KeyCode::KeyF), pad::RT),          // super menu
    (Key::Board(KeyCode::KeyR), pad::EXTRA3),      // ultimate menu
    (Key::Board(KeyCode::Digit1), pad::DPAD_LEFT), // scouter
    (Key::Board(KeyCode::KeyY), pad::EXTRA1),      // stamina break (light)
    (Key::Board(KeyCode::KeyH), pad::EXTRA2),      // stamina break (heavy)
];

/// Everything a player can change about their controls.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlSettings {
    pub keys: Vec<(Key, u32)>,
    pub buttons: ButtonMap,
    pub flick_assist: FlickAssist,
    pub camera: CameraOptions,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self {
            keys: DEFAULT_KEYS.to_vec(),
            buttons: ButtonMap::default(),
            flick_assist: FlickAssist::Original,
            camera: CameraOptions::default(),
        }
    }
}

impl ControlSettings {
    pub fn layout(&self) -> Arc<PadLayout> {
        Arc::new(self.buttons.layout())
    }

    /// What the sim needs of these settings and the environment, for setups
    /// that have to be the same elsewhere or later.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn for_match(&self) -> toki_net::Controls {
        toki_net::Controls {
            layout: (*self.layout()).clone(),
            flick_assist: self.flick_assist,
            homebrew: toki_sim::Homebrew::from_env(|name| std::env::var(name).ok()),
        }
    }

    /// Applies a `controls.cfg` on top of these settings. Each line is
    /// `key <KeyName> = <pad>`, `<function> = <pad>` or an option such as
    /// `flick_assist = original|lenient`; `#` starts a comment. Returns one
    /// message per line it could not use.
    pub fn apply_config(&mut self, text: &str) -> Vec<String> {
        let mut errors = Vec::new();
        let mut keys_reset = false;
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((lhs, rhs)) = line.split_once('=') else {
                errors.push(format!("line {}: expected `name = value`", n + 1));
                continue;
            };
            let (lhs, rhs) = (lhs.trim(), rhs.trim().to_ascii_lowercase());
            let result = if let Some(key) = lhs.strip_prefix("key ") {
                // The first `key` line replaces the default keyboard map.
                if !keys_reset {
                    self.keys.clear();
                    keys_reset = true;
                }
                match (key_from_name(key.trim()), pad_from_name(&rhs)) {
                    (Some(k), Some(p)) => {
                        self.keys.push((k, p));
                        Ok(())
                    }
                    (None, _) => Err(format!("unknown key `{}`", key.trim())),
                    (_, None) => Err(format!("unknown pad button `{rhs}`")),
                }
            } else {
                self.apply_setting(&lhs.to_ascii_lowercase(), &rhs)
            };
            if let Err(e) = result {
                errors.push(format!("line {}: {e}", n + 1));
            }
        }
        errors
    }

    /// One setting of a `controls.cfg` other than a key, in small letters.
    pub fn apply_setting(&mut self, name: &str, value: &str) -> Result<(), String> {
        match name {
            "boost_hold_frames" => {
                return Err(
                    "boost_hold_frames is no longer used: the boost dash's start \
                     animation decides tap (step) versus hold"
                        .to_string(),
                );
            }
            "flick_assist" => {
                self.flick_assist = match value {
                    "original" => FlickAssist::Original,
                    "lenient" => FlickAssist::Lenient,
                    _ => {
                        return Err(format!(
                            "flick_assist is `original` or `lenient`, not `{value}`"
                        ));
                    }
                };
                return Ok(());
            }
            "camera_speed" => {
                self.camera.speed = value
                    .parse()
                    .ok()
                    .filter(|speed| (1..=10).contains(speed))
                    .ok_or_else(|| format!("camera_speed is 1 to 10, not `{value}`"))?;
                return Ok(());
            }
            "camera_invert_x" | "camera_invert_y" => {
                let invert = match value {
                    "yes" => true,
                    "no" => false,
                    _ => return Err(format!("{name} is `yes` or `no`, not `{value}`")),
                };
                if name == "camera_invert_x" {
                    self.camera.invert_x = invert;
                } else {
                    self.camera.invert_y = invert;
                }
                return Ok(());
            }
            _ => {}
        }
        let b = &mut self.buttons;
        let slot = match name {
            "light" => &mut b.light,
            "heavy" => &mut b.heavy,
            "ki_blast" => &mut b.ki_blast,
            "jump" => &mut b.jump,
            "guard" => &mut b.guard,
            "skill_menu" => &mut b.skill_menu,
            "boost_step" => &mut b.boost_step,
            "boost" => &mut b.boost,
            "ultimate_menu" => &mut b.ultimate_menu,
            "descend" => &mut b.descend,
            "lock_on" => &mut b.lock_on,
            "switch_target" => &mut b.switch_target,
            "stamina_break_light" => &mut b.stamina_break_light,
            "stamina_break_heavy" => &mut b.stamina_break_heavy,
            "flick_forward" => &mut b.flick_forward,
            "scouter" => &mut b.scouter,
            _ => return Err(format!("unknown setting `{name}`")),
        };
        *slot = pad_from_name(value).ok_or_else(|| format!("unknown pad button `{value}`"))?;
        Ok(())
    }
}

/// Pad button names for `controls.cfg`. `none` unbinds.
pub const PAD_NAMES: &[(&str, u32)] = &[
    ("none", 0),
    ("south", pad::SOUTH),
    ("a", pad::SOUTH),
    ("east", pad::EAST),
    ("b", pad::EAST),
    ("west", pad::WEST),
    ("x", pad::WEST),
    ("north", pad::NORTH),
    ("y", pad::NORTH),
    ("lb", pad::LB),
    ("rb", pad::RB),
    ("lt", pad::LT),
    ("rt", pad::RT),
    ("ls", pad::LS),
    ("rs", pad::RS),
    ("dpad_up", pad::DPAD_UP),
    ("dpad_down", pad::DPAD_DOWN),
    ("dpad_left", pad::DPAD_LEFT),
    ("dpad_right", pad::DPAD_RIGHT),
    ("start", pad::START),
    ("select", pad::SELECT),
    ("extra1", pad::EXTRA1),
    ("extra2", pad::EXTRA2),
    ("extra3", pad::EXTRA3),
    ("extra4", pad::EXTRA4),
];

fn pad_from_name(name: &str) -> Option<u32> {
    PAD_NAMES.iter().find(|(n, _)| *n == name).map(|&(_, b)| b)
}

/// `MouseLeft`, `MouseRight`, `MouseMiddle`, `MouseBack`, `MouseForward`, or a
/// name that [`key_code_from_name`] knows.
fn key_from_name(name: &str) -> Option<Key> {
    let button = match name {
        "MouseLeft" => MouseButton::Left,
        "MouseRight" => MouseButton::Right,
        "MouseMiddle" => MouseButton::Middle,
        "MouseBack" => MouseButton::Back,
        "MouseForward" => MouseButton::Forward,
        _ => return key_code_from_name(name).map(Key::Board),
    };
    Some(Key::Mouse(button))
}

/// Key names as winit's `KeyCode` spells them, for the keys a fighter is
/// likely to use: `KeyA`..`KeyZ`, `Digit0`..`Digit9`, and a few others.
fn key_code_from_name(name: &str) -> Option<KeyCode> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    if let Some(c) = name.strip_prefix("Key").filter(|c| c.len() == 1) {
        let c = c.as_bytes()[0];
        return c.is_ascii_uppercase().then(|| LETTERS[(c - b'A') as usize]);
    }
    if let Some(c) = name.strip_prefix("Digit").filter(|c| c.len() == 1) {
        let c = c.as_bytes()[0];
        return c.is_ascii_digit().then(|| DIGITS[(c - b'0') as usize]);
    }
    Some(match name {
        "Space" => Space,
        "ShiftLeft" => ShiftLeft,
        "ShiftRight" => ShiftRight,
        "ControlLeft" => ControlLeft,
        "ControlRight" => ControlRight,
        "AltLeft" => AltLeft,
        "AltRight" => AltRight,
        "Enter" => Enter,
        "Backspace" => Backspace,
        "CapsLock" => CapsLock,
        "ArrowUp" => ArrowUp,
        "ArrowDown" => ArrowDown,
        "ArrowLeft" => ArrowLeft,
        "ArrowRight" => ArrowRight,
        "Semicolon" => Semicolon,
        "Quote" => Quote,
        "Comma" => Comma,
        "Period" => Period,
        "Slash" => Slash,
        "BracketLeft" => BracketLeft,
        "BracketRight" => BracketRight,
        _ => return None,
    })
}

/// Raw device state before quantization.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeviceState {
    /// [`pad`] bits.
    pub buttons: u32,
    /// Stick `(x, y)`: `+x` right, `+y` forward, each in `[-1, 1]`.
    pub stick: (f32, f32),
    /// Right stick, same axes. Stays local: it only turns the camera.
    pub look: (f32, f32),
}

impl DeviceState {
    /// Merges another device: buttons are OR-ed, the more tilted stick wins.
    pub fn merge(self, other: DeviceState) -> DeviceState {
        let tilt = |s: (f32, f32)| s.0 * s.0 + s.1 * s.1;
        let more = |a, b| if tilt(b) > tilt(a) { b } else { a };
        DeviceState {
            buttons: self.buttons | other.buttons,
            stick: more(self.stick, other.stick),
            look: more(self.look, other.look),
        }
    }

    /// Quantizes into the per-tick input, relative to the local camera yaw.
    pub fn to_player_input(self, camera_yaw_radians: f32) -> PlayerInput {
        PlayerInput {
            buttons: self.buttons & pad::ALL,
            stick_x: PlayerInput::quantize_axis(self.stick.0),
            stick_y: PlayerInput::quantize_axis(self.stick.1),
            camera_yaw: radians_to_bam16(camera_yaw_radians),
        }
    }
}

pub fn keyboard_state(
    keys: &HashSet<KeyCode>,
    mouse: &HashSet<MouseButton>,
    bindings: &[(Key, u32)],
) -> DeviceState {
    let mut s = DeviceState::default();
    for (key, bits) in bindings {
        let is_down = match key {
            Key::Board(code) => keys.contains(code),
            Key::Mouse(button) => mouse.contains(button),
        };
        if is_down {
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
    s.look = (
        axis(KeyCode::ArrowRight, KeyCode::ArrowLeft),
        axis(KeyCode::ArrowUp, KeyCode::ArrowDown),
    );
    s
}

/// Gamepads through gilrs (Windows Gaming Input, IOKit on macOS, the
/// Gamepad API in browsers). Linux desktop builds skip gamepads so they do
/// not need libudev.
pub struct Gamepads {
    #[cfg(not(target_os = "linux"))]
    gilrs: Option<gilrs::Gilrs>,
    /// The gilrs pad last written to the log.
    #[cfg(not(target_os = "linux"))]
    reported: Option<gilrs::GamepadId>,
}

impl Gamepads {
    pub fn new() -> Self {
        #[cfg(not(target_os = "linux"))]
        {
            // Without the default filters: they treat a right stick and a
            // trigger that a wrong mapping calls one stick as a pair.
            let gilrs = match gilrs::GilrsBuilder::new()
                .with_default_filters(false)
                .set_update_state(false)
                .build()
            {
                Ok(g) => Some(g),
                Err(err) => {
                    log::warn!("gamepad support unavailable: {err}");
                    None
                }
            };
            Self {
                gilrs,
                reported: None,
            }
        }
        #[cfg(target_os = "linux")]
        Self {}
    }

    /// Drains events and reads the first connected pad. Buttons map one to
    /// one onto [`pad`] bits; what they do is the [`ButtonMap`]'s business.
    pub fn poll(&mut self) -> DeviceState {
        #[cfg(not(target_os = "linux"))]
        if let Some(gilrs) = &mut self.gilrs {
            use gilrs::ev::filter::{Filter, axis_dpad_to_button};
            use gilrs::{Axis, Button};
            while let Some(event) = gilrs.next_event().filter_ev(&axis_dpad_to_button, gilrs) {
                gilrs.update(&event);
            }
            let Some((id, gp)) = gilrs.gamepads().next() else {
                self.reported = None;
                return DeviceState::default();
            };
            if self.reported.replace(id) != Some(id) {
                log::info!(
                    "using gamepad {:?} (vendor {:04x?}, product {:04x?}, mapping {:?})",
                    gp.name(),
                    gp.vendor_id(),
                    gp.product_id(),
                    gp.mapping_source()
                );
            }
            const MAP: &[(Button, u32)] = &[
                (Button::South, pad::SOUTH),
                (Button::East, pad::EAST),
                (Button::West, pad::WEST),
                (Button::North, pad::NORTH),
                (Button::LeftTrigger, pad::LB),
                (Button::RightTrigger, pad::RB),
                (Button::LeftTrigger2, pad::LT),
                (Button::RightTrigger2, pad::RT),
                (Button::LeftThumb, pad::LS),
                (Button::RightThumb, pad::RS),
                (Button::DPadUp, pad::DPAD_UP),
                (Button::DPadDown, pad::DPAD_DOWN),
                (Button::DPadLeft, pad::DPAD_LEFT),
                (Button::DPadRight, pad::DPAD_RIGHT),
                (Button::Start, pad::START),
                (Button::Select, pad::SELECT),
            ];
            let mut s = DeviceState::default();
            for &(b, bits) in MAP {
                if gp.is_pressed(b) {
                    s.buttons |= bits;
                }
            }
            let tilt = |(x, y): (f32, f32)| {
                const DEADZONE: f32 = 0.15;
                if x * x + y * y < DEADZONE * DEADZONE {
                    (0.0, 0.0)
                } else {
                    (x, y)
                }
            };
            s.stick = tilt((gp.value(Axis::LeftStickX), gp.value(Axis::LeftStickY)));
            s.look = tilt(
                misnumbered_right_stick(&gp)
                    .unwrap_or_else(|| (gp.value(Axis::RightStickX), gp.value(Axis::RightStickY))),
            );
            return s;
        }
        DeviceState::default()
    }
}

/// The right stick of a pad whose entry in gilrs's mapping table is wrong for
/// Windows Gaming Input. The table numbers axes as DirectInput does, Windows
/// Gaming Input numbers them in the order the pad lists them.
#[cfg(not(target_os = "linux"))]
fn misnumbered_right_stick(pad: &gilrs::Gamepad) -> Option<(f32, f32)> {
    // 8BitDo Ultimate 2 in its DirectInput mode: left stick, right stick,
    // right trigger, left trigger. The table has the right stick at 3 and 4.
    const ULTIMATE_2: (u16, u16) = (0x2dc8, 0x6012);
    const RIGHT_STICK: (u32, u32) = (2, 3);
    if !cfg!(windows)
        || pad.mapping_source() != gilrs::MappingSource::SdlMappings
        || (pad.vendor_id()?, pad.product_id()?) != ULTIMATE_2
    {
        return None;
    }
    // `Code` packs the kind, 1 for an axis, above the number.
    let axis = |number: u32| {
        pad.state()
            .axes()
            .find(|(code, _)| code.into_u32() == (1 << 16 | number))
            .map_or(0.0, |(_, data)| data.value())
    };
    // The pad counts down as positive, and gilrs only flips what it takes
    // for a Y axis.
    Some((axis(RIGHT_STICK.0), -axis(RIGHT_STICK.1)))
}

#[cfg(test)]
mod tests {
    use toki_sim::input::buttons;
    use toki_sim::pad::CommandPad;

    use super::*;

    #[test]
    fn config_rebinds_keys_and_buttons() {
        let mut s = ControlSettings::default();
        let errors = s.apply_config(
            "# swap boost/step and descend\n\
             boost_step = lb\n\
             descend = lt\n\
             boost_hold_frames = 8\n\
             flick_assist = lenient\n\
             camera_speed = 8\n\
             camera_speed = 11\n\
             camera_invert_y = yes\n\
             key KeyJ = x\n\
             key ShiftLeft = lb  # now boost/step\n\
             key MouseBack = extra2\n\
             bogus = a\n",
        );
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert_eq!(s.buttons.boost_step, pad::LB);
        assert_eq!(s.buttons.descend, pad::LT);
        assert_eq!(s.flick_assist, FlickAssist::Lenient);
        assert_eq!(
            (s.camera.speed, s.camera.invert_x, s.camera.invert_y),
            (8, false, true)
        );
        assert_eq!(
            s.keys,
            vec![
                (Key::Board(KeyCode::KeyJ), pad::WEST),
                (Key::Board(KeyCode::ShiftLeft), pad::LB),
                (Key::Mouse(MouseButton::Back), pad::EXTRA2),
            ]
        );
    }

    /// The BCM buttons that the default keys give.
    fn pressed(keys: &[KeyCode], mouse: &[MouseButton]) -> u32 {
        let s = ControlSettings::default();
        let (keys, mouse) = (keys.iter().copied(), mouse.iter().copied());
        let state = keyboard_state(&keys.collect(), &mouse.collect(), &s.keys);
        CommandPad::new(s.layout()).update(state.buttons).buttons
    }

    #[test]
    fn default_keys_are_the_games() {
        use KeyCode::*;
        assert_eq!(pressed(&[], &[MouseButton::Left]), buttons::LIGHT);
        assert_eq!(pressed(&[], &[MouseButton::Right]), buttons::HEAVY);
        assert_eq!(pressed(&[], &[MouseButton::Middle]), buttons::LOCK_ON);
        assert_eq!(pressed(&[KeyQ], &[]), buttons::KIBLAST);
        assert_eq!(pressed(&[Space], &[]), buttons::JUMP | buttons::ASCEND);
        assert_eq!(pressed(&[KeyE], &[]), buttons::GUARD);
        assert_eq!(pressed(&[AltLeft], &[]), buttons::DESCEND);
        assert_eq!(pressed(&[ShiftLeft], &[]), buttons::BOOST);
        assert_eq!(pressed(&[KeyF], &[]), buttons::SKILL_MOD);
        assert_eq!(pressed(&[KeyR], &[]), buttons::ULT_MOD);
        // Boosting into a super must not turn it into an ultimate.
        let boosting = buttons::BOOST | buttons::SKILL_MOD;
        assert_eq!(pressed(&[ShiftLeft, KeyF], &[]), boosting);
    }
}
