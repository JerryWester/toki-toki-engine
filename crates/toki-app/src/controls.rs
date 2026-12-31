//! Keyboard and gamepad mapping to the sim's [`PlayerInput`], and the
//! player's control settings.
//!
//! Both the keys and the pad's buttons are bound to a [`Function`] on this
//! machine ([`Bindings`]), from the options menu or a `controls.cfg` text file
//! (see `docs/CONTROLS.md`). The sim gets the [`pad`] bits that stand for the
//! functions in one fixed layout ([`sim_buttons`]), so a binding can change in
//! the middle of a battle, and online the other peer never needs to know it.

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

/// What a key or a button of the pad can be bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Function {
    Light,
    Heavy,
    KiBlast,
    Jump,
    Guard,
    SkillMenu,
    /// Boost that opens the ultimates together with the skill menu.
    BoostStep,
    /// Boost alone, as the game has it on the keyboard.
    Boost,
    UltimateMenu,
    Descend,
    LockOn,
    SwitchTarget,
    StaminaBreakLight,
    StaminaBreakHeavy,
    /// While it is held, light and heavy are the stamina breaks.
    StaminaBreakModifier,
    FlickForward,
    Scouter,
}

impl Function {
    /// With their names in `controls.cfg`.
    const ALL: [(Self, &'static str); 17] = [
        (Self::Light, "light"),
        (Self::Heavy, "heavy"),
        (Self::KiBlast, "ki_blast"),
        (Self::Jump, "jump"),
        (Self::Guard, "guard"),
        (Self::SkillMenu, "skill_menu"),
        (Self::BoostStep, "boost_step"),
        (Self::Boost, "boost"),
        (Self::UltimateMenu, "ultimate_menu"),
        (Self::Descend, "descend"),
        (Self::LockOn, "lock_on"),
        (Self::SwitchTarget, "switch_target"),
        (Self::StaminaBreakLight, "stamina_break_light"),
        (Self::StaminaBreakHeavy, "stamina_break_heavy"),
        (Self::StaminaBreakModifier, "stamina_break_modifier"),
        (Self::FlickForward, "flick_forward"),
        (Self::Scouter, "scouter"),
    ];

    fn from_name(name: &str) -> Option<Self> {
        let function = Self::ALL.iter().find(|(_, n)| *n == name);
        function.map(|&(function, _)| function)
    }

    /// The button that a map has it on, 0 for none.
    fn button_in(self, map: &ButtonMap) -> u32 {
        *self.slot(&mut map.clone())
    }

    fn slot(self, map: &mut ButtonMap) -> &mut u32 {
        match self {
            Self::Light => &mut map.light,
            Self::Heavy => &mut map.heavy,
            Self::KiBlast => &mut map.ki_blast,
            Self::Jump => &mut map.jump,
            Self::Guard => &mut map.guard,
            Self::SkillMenu => &mut map.skill_menu,
            Self::BoostStep => &mut map.boost_step,
            Self::Boost => &mut map.boost,
            Self::UltimateMenu => &mut map.ultimate_menu,
            Self::Descend => &mut map.descend,
            Self::LockOn => &mut map.lock_on,
            Self::SwitchTarget => &mut map.switch_target,
            Self::StaminaBreakLight => &mut map.stamina_break_light,
            Self::StaminaBreakHeavy => &mut map.stamina_break_heavy,
            Self::StaminaBreakModifier => &mut map.stamina_break_modifier,
            Self::FlickForward => &mut map.flick_forward,
            Self::Scouter => &mut map.scouter,
        }
    }
}

/// The buttons that stand for the functions in what the sim gets.
pub fn sim_buttons() -> ButtonMap {
    ButtonMap {
        switch_target: pad::DPAD_RIGHT,
        flick_forward: pad::DPAD_UP,
        stamina_break_modifier: pad::RS,
        ..ButtonMap::default()
    }
}

/// Default keys: XV2's own (`s_default_scan_keys` in the decomp's
/// `InputMgr.cpp`), except for the stamina breaks. The game also has the mouse
/// wheel for changing the target.
pub const DEFAULT_KEYS: &[(Key, Function)] = &[
    (Key::Mouse(MouseButton::Left), Function::Light),
    (Key::Mouse(MouseButton::Right), Function::Heavy),
    (Key::Board(KeyCode::KeyQ), Function::KiBlast),
    (Key::Board(KeyCode::Space), Function::Jump),
    (Key::Board(KeyCode::KeyE), Function::Guard),
    (Key::Board(KeyCode::AltLeft), Function::Descend),
    (Key::Board(KeyCode::ShiftLeft), Function::Boost),
    (Key::Mouse(MouseButton::Middle), Function::LockOn),
    (Key::Board(KeyCode::KeyF), Function::SkillMenu),
    (Key::Board(KeyCode::KeyR), Function::UltimateMenu),
    (Key::Board(KeyCode::Digit1), Function::Scouter),
    (Key::Board(KeyCode::KeyY), Function::StaminaBreakLight),
    (Key::Board(KeyCode::KeyH), Function::StaminaBreakHeavy),
];

/// Something that can be bound: a key, or a button of the pad ([`pad`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Pad(u32),
}

/// What every key and button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bindings {
    pub keys: Vec<(Key, Function)>,
    /// The pad's buttons. Those that a pad does not have, such as
    /// [`pad::EXTRA1`], mean none.
    pub buttons: ButtonMap,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            keys: DEFAULT_KEYS.to_vec(),
            buttons: ButtonMap::default(),
        }
    }
}

impl Bindings {
    /// The first key of a function.
    pub fn key(&self, function: Function) -> Option<Key> {
        let mut keys = self.keys.iter();
        keys.find(|(_, f)| *f == function).map(|&(key, _)| key)
    }

    /// The pad's button for a function, if the pad has it.
    pub fn button(&self, function: Function) -> Option<u32> {
        let button = function.button_in(&self.buttons);
        (button & PAD_BUTTONS != 0).then_some(button)
    }

    /// Whether something other than `function` is on this key or button.
    pub fn is_taken(&self, input: Input, function: Function) -> bool {
        match input {
            Input::Key(key) => self.keys.iter().any(|&(k, f)| k == key && f != function),
            Input::Pad(button) => (Function::ALL.iter())
                .any(|&(f, _)| f != function && f.button_in(&self.buttons) == button),
        }
    }

    /// Puts a function on this key or button alone. What was on it before has
    /// none then.
    pub fn bind(&mut self, input: Input, function: Function) {
        match input {
            Input::Key(key) => {
                self.keys.retain(|&(k, f)| k != key && f != function);
                self.keys.push((key, function));
            }
            Input::Pad(button) => {
                for (other, _) in Function::ALL {
                    let slot = other.slot(&mut self.buttons);
                    if *slot == button {
                        *slot = 0;
                    }
                }
                *function.slot(&mut self.buttons) = button;
            }
        }
    }

    pub fn clear_keys(&mut self, function: Function) {
        self.keys.retain(|&(_, f)| f != function);
    }

    pub fn clear_button(&mut self, function: Function) {
        *function.slot(&mut self.buttons) = 0;
    }

    /// A pad's own buttons as those that the sim takes for their functions.
    pub fn pad_state(&self, pad: DeviceState) -> DeviceState {
        let sim = sim_buttons();
        let pressed = Function::ALL.iter().filter(|(f, _)| {
            let button = f.button_in(&self.buttons) & PAD_BUTTONS;
            pad.buttons & button != 0
        });
        DeviceState {
            buttons: pressed.fold(0, |all, (f, _)| all | f.button_in(&sim)),
            ..pad
        }
    }

    /// What differs from `before`, by the names of [`ControlSettings::apply_setting`].
    pub fn changes_since(&self, before: &Self) -> Vec<(String, String)> {
        let keys = |bindings: &Self, function| {
            let keys = bindings.keys.iter().filter(|(_, f)| *f == function);
            let names: Vec<_> = keys.map(|&(key, _)| config_name(key)).collect();
            match names.is_empty() {
                true => "none".to_owned(),
                false => names.join(", "),
            }
        };
        let button = |bindings: &Self, function: Function| {
            let button = function.button_in(&bindings.buttons);
            // The last name is the Xbox pad's.
            let name = PAD_NAMES.iter().rfind(|(_, b)| *b == button);
            name.map_or("none", |(name, _)| name).to_owned()
        };
        let mut changes = Vec::new();
        for (function, name) in Function::ALL {
            for (name, now, old) in [
                (
                    name.to_owned(),
                    button(self, function),
                    button(before, function),
                ),
                (
                    format!("{name}{KEY_SUFFIX}"),
                    keys(self, function),
                    keys(before, function),
                ),
            ] {
                if now != old {
                    changes.push((name, now));
                }
            }
        }
        changes
    }
}

/// What the name of a function ends with when it is about its key.
const KEY_SUFFIX: &str = "_key";
/// The buttons that a pad has.
const PAD_BUTTONS: u32 = pad::ALL & !(pad::EXTRA1 | pad::EXTRA2 | pad::EXTRA3 | pad::EXTRA4)
    | (pad::L4 | pad::R4 | pad::L5 | pad::R5);

/// The kinds of flick with their names in `controls.cfg`.
const FLICK_NAMES: [(FlickAssist, &str); 3] = [
    (FlickAssist::Original, "original"),
    (FlickAssist::Lenient, "lenient"),
    (FlickAssist::Off, "off"),
];

pub fn flick_name(flick: FlickAssist) -> &'static str {
    let name = FLICK_NAMES.iter().find(|(f, _)| *f == flick);
    name.map_or("original", |(_, name)| name)
}

/// Everything a player can change about their controls.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlSettings {
    pub bindings: Bindings,
    pub flick_assist: FlickAssist,
    pub camera: CameraOptions,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self {
            bindings: Bindings::default(),
            flick_assist: FlickAssist::Original,
            camera: CameraOptions::default(),
        }
    }
}

impl ControlSettings {
    pub fn layout(&self) -> Arc<PadLayout> {
        Arc::new(sim_buttons().layout())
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
    /// `<function> = <pad>`, `<function>_key = <KeyName>`,
    /// `key <KeyName> = <pad>` for what is on that button, or an option such
    /// as `flick_assist = original|lenient|off`; `#` starts a comment. Returns one
    /// message per line it could not use.
    pub fn apply_config(&mut self, text: &str) -> Vec<String> {
        let mut errors = Vec::new();
        // Of the `key` lines, which count once every button is known.
        let mut keys = Vec::new();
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
                match (key_from_name(key.trim()), pad_from_name(&rhs)) {
                    (Some(k), Some(p)) => {
                        keys.push((k, p));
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
        if !keys.is_empty() {
            // They replace the whole keyboard map.
            let on = |button| {
                let functions = Function::ALL.iter().map(|&(f, _)| f);
                let buttons = &self.bindings.buttons;
                functions.filter(move |f| button != 0 && f.button_in(buttons) == button)
            };
            let keys = keys.into_iter();
            let all = keys.flat_map(|(key, button)| on(button).map(move |f| (key, f)));
            self.bindings.keys = all.collect();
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
                let flick = FLICK_NAMES.iter().find(|(_, name)| *name == value);
                self.flick_assist = flick.map(|&(flick, _)| flick).ok_or_else(|| {
                    format!("flick_assist is `original`, `lenient` or `off`, not `{value}`")
                })?;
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
        if let Some(function) = name.strip_suffix(KEY_SUFFIX).and_then(Function::from_name) {
            let names = value.split(',').map(str::trim);
            let keys = names.filter(|name| *name != "none").map(|name| {
                let key = key_from_name(name).ok_or_else(|| format!("unknown key `{name}`"));
                key.map(|key| (key, function))
            });
            let keys = keys.collect::<Result<Vec<_>, _>>()?;
            self.bindings.clear_keys(function);
            self.bindings.keys.extend(keys);
            return Ok(());
        }
        let function =
            Function::from_name(name).ok_or_else(|| format!("unknown setting `{name}`"))?;
        *function.slot(&mut self.bindings.buttons) =
            pad_from_name(value).ok_or_else(|| format!("unknown pad button `{value}`"))?;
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
    ("l4", pad::L4),
    ("r4", pad::R4),
    ("l5", pad::L5),
    ("r5", pad::R5),
    ("extra1", pad::EXTRA1),
    ("extra2", pad::EXTRA2),
    ("extra3", pad::EXTRA3),
    ("extra4", pad::EXTRA4),
];

fn pad_from_name(name: &str) -> Option<u32> {
    PAD_NAMES.iter().find(|(n, _)| *n == name).map(|&(_, b)| b)
}

const MOUSE_NAMES: [(&str, MouseButton); 5] = [
    ("MouseLeft", MouseButton::Left),
    ("MouseRight", MouseButton::Right),
    ("MouseMiddle", MouseButton::Middle),
    ("MouseBack", MouseButton::Back),
    ("MouseForward", MouseButton::Forward),
];

/// The keys that can be bound, by winit's names, with Windows' key codes,
/// which are also the numbers of their pictures.
#[rustfmt::skip]
const KEYS: &[(KeyCode, u16)] = {
    use KeyCode::*;
    &[
        (KeyA, 65), (KeyB, 66), (KeyC, 67), (KeyD, 68), (KeyE, 69), (KeyF, 70),
        (KeyG, 71), (KeyH, 72), (KeyI, 73), (KeyJ, 74), (KeyK, 75), (KeyL, 76),
        (KeyM, 77), (KeyN, 78), (KeyO, 79), (KeyP, 80), (KeyQ, 81), (KeyR, 82),
        (KeyS, 83), (KeyT, 84), (KeyU, 85), (KeyV, 86), (KeyW, 87), (KeyX, 88),
        (KeyY, 89), (KeyZ, 90),
        (Digit0, 48), (Digit1, 49), (Digit2, 50), (Digit3, 51), (Digit4, 52),
        (Digit5, 53), (Digit6, 54), (Digit7, 55), (Digit8, 56), (Digit9, 57),
        (Numpad0, 96), (Numpad1, 97), (Numpad2, 98), (Numpad3, 99), (Numpad4, 100),
        (Numpad5, 101), (Numpad6, 102), (Numpad7, 103), (Numpad8, 104), (Numpad9, 105),
        (NumpadMultiply, 106), (NumpadAdd, 107), (NumpadSubtract, 109),
        (NumpadDecimal, 110), (NumpadDivide, 111),
        (F1, 112), (F2, 113), (F3, 114), (F4, 115), (F5, 116), (F6, 117),
        (F7, 118), (F8, 119), (F9, 120), (F10, 121), (F12, 123),
        (Space, 32), (Enter, 13), (Backspace, 8), (Tab, 9), (CapsLock, 20),
        (ShiftLeft, 160), (ShiftRight, 161), (ControlLeft, 162), (ControlRight, 163),
        (AltLeft, 164), (AltRight, 165),
        (ArrowLeft, 37), (ArrowUp, 38), (ArrowRight, 39), (ArrowDown, 40),
        (PageUp, 33), (PageDown, 34), (End, 35), (Home, 36), (Insert, 45), (Delete, 46),
        (Semicolon, 186), (Equal, 187), (Comma, 188), (Minus, 189), (Period, 190),
        (Slash, 191), (Backquote, 192), (BracketLeft, 219), (Backslash, 220),
        (BracketRight, 221), (Quote, 222),
    ]
};

/// Keys that always do the same thing in a battle.
const FIXED_KEYS: [KeyCode; 13] = [
    KeyCode::KeyW,
    KeyCode::KeyA,
    KeyCode::KeyS,
    KeyCode::KeyD,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
    KeyCode::KeyM,
    KeyCode::Tab,
    KeyCode::Home,
    KeyCode::PageUp,
    KeyCode::PageDown,
];

/// A key's name in `controls.cfg`.
fn config_name(key: Key) -> String {
    match key {
        Key::Board(code) => format!("{code:?}"),
        Key::Mouse(button) => {
            let name = MOUSE_NAMES.iter().find(|(_, b)| *b == button);
            name.map_or("none", |(name, _)| name).to_owned()
        }
    }
}

/// The key of such a name, in small or large letters.
fn key_from_name(name: &str) -> Option<Key> {
    let mouse = (MOUSE_NAMES.iter()).find(|(n, _)| n.eq_ignore_ascii_case(name));
    if let Some(&(_, button)) = mouse {
        return Some(Key::Mouse(button));
    }
    let code = (KEYS.iter()).find(|(code, _)| format!("{code:?}").eq_ignore_ascii_case(name));
    code.map(|&(code, _)| Key::Board(code))
}

impl Key {
    /// Whether the options can put a function on it.
    pub fn can_be_bound(self) -> bool {
        match self {
            Self::Board(code) => {
                !FIXED_KEYS.contains(&code) && KEYS.iter().any(|(c, _)| *c == code)
            }
            Self::Mouse(button) => MOUSE_NAMES.iter().any(|(_, b)| *b == button),
        }
    }

    /// The number of its picture (`COMMAND_en.emb`), or 0.
    pub fn picture(self) -> u16 {
        match self {
            Self::Mouse(MouseButton::Left) => 1,
            Self::Mouse(MouseButton::Right) => 2,
            Self::Mouse(MouseButton::Middle) => 4,
            Self::Mouse(MouseButton::Back) => 5,
            Self::Mouse(MouseButton::Forward) => 6,
            Self::Mouse(MouseButton::Other(_)) => 0,
            Self::Board(code) => {
                let key = KEYS.iter().find(|(c, _)| *c == code);
                key.map_or(0, |&(_, number)| number)
            }
        }
    }

    /// What a player calls it.
    pub fn name(self) -> String {
        let name = match self {
            Self::Mouse(button) => return format!("{button:?} mouse"),
            Self::Board(code) => format!("{code:?}"),
        };
        let short = (name.strip_prefix("Key")).or_else(|| name.strip_prefix("Digit"));
        short.map(str::to_owned).unwrap_or(name)
    }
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
    bindings: &[(Key, Function)],
) -> DeviceState {
    let mut s = DeviceState::default();
    let sim = sim_buttons();
    for (key, function) in bindings {
        let is_down = match key {
            Key::Board(code) => keys.contains(code),
            Key::Mouse(button) => mouse.contains(button),
        };
        if is_down {
            s.buttons |= function.button_in(&sim);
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

/// Gamepads through gilrs (Windows Gaming Input, evdev on Linux, IOKit on
/// macOS, the Gamepad API in browsers). Linux builds only have them with the
/// feature `linux-devices`, because they need libudev.
pub struct Gamepads {
    #[cfg(has_devices)]
    gilrs: Option<gilrs::Gilrs>,
    /// The gilrs pad last written to the log.
    #[cfg(has_devices)]
    reported: Option<gilrs::GamepadId>,
    /// Steam's virtual pad, see [`crate::xinput`].
    #[cfg(windows)]
    xinput: crate::xinput::XInputPad,
    #[cfg(windows)]
    is_under_steam: bool,
}

impl Gamepads {
    pub fn new() -> Self {
        #[cfg(has_devices)]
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
                #[cfg(windows)]
                xinput: Default::default(),
                #[cfg(windows)]
                is_under_steam: crate::xinput::is_under_steam(),
            }
        }
        #[cfg(not(has_devices))]
        Self {}
    }

    /// Drains events and reads the first connected pad. Buttons map one to
    /// one onto [`pad`] bits; what they do is up to [`Bindings::pad_state`].
    pub fn poll(&mut self) -> DeviceState {
        #[cfg(has_devices)]
        if let Some(gilrs) = &mut self.gilrs {
            use gilrs::ev::filter::{Filter, axis_dpad_to_button};
            use gilrs::{Axis, Button, EventType};
            while let Some(event) = gilrs.next_event().filter_ev(&axis_dpad_to_button, gilrs) {
                gilrs.update(&event);
                // The number is what a new entry in `GRIPS` needs.
                if let EventType::ButtonPressed(Button::Unknown, code) = event.event {
                    log::info!("gamepad button {} has no name", code.into_u32());
                }
            }
            #[cfg(windows)]
            if (self.is_under_steam
                || gilrs
                    .gamepads()
                    .any(|(_, pad)| pad.vendor_id() == Some(VALVE)))
                && let Some(state) = self.xinput.poll()
            {
                self.reported = None;
                return state;
            }
            let pads = || gilrs.gamepads().filter(|(_, pad)| !is_unreadable(pad));
            // One whose buttons are known goes before one where they are guessed.
            let known = pads().find(|(_, pad)| !is_guessed(pad));
            let Some((id, gp)) = known.or_else(|| pads().next()) else {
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
            s.buttons |= grip_buttons(&gp);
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

/// A stick's position, with a dead zone around its middle.
#[cfg(any(has_devices, test))]
pub(crate) fn tilt((x, y): (f32, f32)) -> (f32, f32) {
    const DEADZONE: f32 = 0.15;
    if x * x + y * y < DEADZONE * DEADZONE {
        (0.0, 0.0)
    } else {
        (x, y)
    }
}

/// The vendor of Steam's virtual pad and of the Steam Controller.
#[cfg(has_devices)]
const VALVE: u16 = 0x28de;

/// Whether gilrs only numbers the pad's buttons and guesses what they are:
/// Windows doesn't take it for an Xbox pad and gilrs's table lacks it.
#[cfg(has_devices)]
fn is_guessed(pad: &gilrs::Gamepad) -> bool {
    cfg!(windows)
        && pad.uuid() != [0; 16]
        && pad.mapping_source() != gilrs::MappingSource::SdlMappings
}

/// A real Steam Controller. Guessing its buttons can leave some held for good.
#[cfg(has_devices)]
fn is_unreadable(pad: &gilrs::Gamepad) -> bool {
    is_guessed(pad) && pad.vendor_id() == Some(VALVE)
}

/// Vendor and product of the 8BitDo Ultimate 2 in its DirectInput mode.
#[cfg(has_devices)]
const ULTIMATE_2: (u16, u16) = (0x2dc8, 0x6012);

/// The grip buttons of known pads: vendor and product, the button's number and
/// its bit. gilrs has no names for such buttons.
#[cfg(has_devices)]
const GRIPS: &[((u16, u16), u32, u32)] = &[
    // L4 and R4 beside the bumpers, PL and PR on the back. The numbers are
    // those of the entry in SDL's gamecontrollerdb.txt.
    (ULTIMATE_2, 16, pad::L4),
    (ULTIMATE_2, 17, pad::R4),
    (ULTIMATE_2, 5, pad::L5),
    (ULTIMATE_2, 2, pad::R5),
];

/// The grip buttons that are held. Only Windows numbers buttons this way.
#[cfg(has_devices)]
fn grip_buttons(pad: &gilrs::Gamepad) -> u32 {
    // A pad that Windows takes for an Xbox one has other codes and no such mapping.
    if !cfg!(windows) || pad.mapping_source() != gilrs::MappingSource::SdlMappings {
        return 0;
    }
    let id = pad.vendor_id().zip(pad.product_id());
    // `Code` packs the kind, 0 for a button, above the number.
    let is_held = |number: u32| {
        let mut buttons = pad.state().buttons();
        buttons.any(|(code, data)| code.into_u32() == number && data.is_pressed())
    };
    let grips = GRIPS.iter().filter(|(known, ..)| Some(*known) == id);
    let held = grips.filter(|(_, number, _)| is_held(*number));
    held.fold(0, |all, (.., bit)| all | bit)
}

/// The right stick of a pad whose entry in gilrs's mapping table is wrong for
/// Windows Gaming Input. The table numbers axes as DirectInput does, Windows
/// Gaming Input numbers them in the order the pad lists them.
#[cfg(has_devices)]
fn misnumbered_right_stick(pad: &gilrs::Gamepad) -> Option<(f32, f32)> {
    // The Ultimate 2 has left stick, right stick, right trigger, left trigger.
    // The table has the right stick at 3 and 4.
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
             key KeyK = rs  # nothing is on it\n\
             bogus = a\n",
        );
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert_eq!(s.bindings.buttons.boost_step, pad::LB);
        assert_eq!(s.bindings.buttons.descend, pad::LT);
        assert_eq!(s.flick_assist, FlickAssist::Lenient);
        assert_eq!(
            (s.camera.speed, s.camera.invert_x, s.camera.invert_y),
            (8, false, true)
        );
        assert_eq!(
            s.bindings.keys,
            vec![
                (Key::Board(KeyCode::KeyJ), Function::Light),
                (Key::Board(KeyCode::ShiftLeft), Function::Guard),
                (Key::Board(KeyCode::ShiftLeft), Function::BoostStep),
                (Key::Mouse(MouseButton::Back), Function::StaminaBreakHeavy),
            ]
        );
    }

    /// The BCM buttons that the default keys give.
    fn pressed(keys: &[KeyCode], mouse: &[MouseButton]) -> u32 {
        let s = ControlSettings::default();
        let (keys, mouse) = (keys.iter().copied(), mouse.iter().copied());
        let state = keyboard_state(&keys.collect(), &mouse.collect(), &s.bindings.keys);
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

    #[test]
    fn a_pad_does_what_its_buttons_are_bound_to() {
        let mut s = ControlSettings::default();
        let pressed = |s: &ControlSettings, buttons| {
            let pad = DeviceState {
                buttons,
                ..Default::default()
            };
            let state = s.bindings.pad_state(pad);
            let out = CommandPad::new(s.layout()).update(state.buttons);
            (out.buttons, out.flick_forward)
        };
        assert_eq!(pressed(&s, pad::WEST), (buttons::LIGHT, false));
        assert_eq!(pressed(&s, pad::START | pad::RS), (0, false));
        assert_eq!(pressed(&s, pad::LT), (buttons::BOOST, false));
        assert_eq!(
            pressed(&s, pad::L4 | pad::R4 | pad::L5 | pad::R5),
            (0, false)
        );
        let pressed_a = pressed(&s, pad::SOUTH);
        assert_ne!(pressed_a.0, 0);
        let ultimates = buttons::SKILL_MOD | buttons::ULT_MOD;
        assert_eq!(pressed(&s, pad::LT | pad::RT), (ultimates, false));

        s.bindings
            .bind(Input::Pad(pad::RS), Function::StaminaBreakHeavy);
        assert_eq!(pressed(&s, pad::RS), (buttons::HEAVY, true));
        s.bindings
            .bind(Input::Pad(pad::RS), Function::StaminaBreakModifier);
        assert_eq!(pressed(&s, pad::RS), (0, false));
        assert_eq!(pressed(&s, pad::RS | pad::WEST), (buttons::LIGHT, true));
        // A grip button takes the jump from A.
        s.bindings.bind(Input::Pad(pad::L5), Function::Jump);
        assert_eq!(s.bindings.button(Function::Jump), Some(pad::L5));
        assert_eq!(pressed(&s, pad::L5), pressed_a);
        assert_eq!(pressed(&s, pad::SOUTH), (0, false));
        // Boost and guard trade places, and the ultimates follow.
        s.bindings.bind(Input::Pad(pad::LB), Function::BoostStep);
        assert_eq!(s.bindings.button(Function::Guard), None);
        s.bindings.bind(Input::Pad(pad::LT), Function::Guard);
        assert_eq!(pressed(&s, pad::LT), (buttons::GUARD, false));
        assert_eq!(pressed(&s, pad::LB | pad::RT), (ultimates, false));
        // The keys stay.
        assert_eq!(s.bindings.keys, DEFAULT_KEYS);
    }

    #[test]
    fn one_key_has_one_function() {
        let mut b = Bindings::default();
        let shift = Key::Board(KeyCode::ShiftLeft);
        assert!(b.is_taken(Input::Key(shift), Function::Jump));
        assert!(!b.is_taken(Input::Key(shift), Function::Boost));
        b.bind(Input::Key(shift), Function::Jump);
        assert_eq!(b.key(Function::Jump), Some(shift));
        assert_eq!(b.key(Function::Boost), None);
        b.clear_keys(Function::Jump);
        assert_eq!(b.key(Function::Jump), None);
    }

    #[test]
    fn every_key_is_found_by_its_name() {
        for &(code, picture) in KEYS {
            let key = Key::Board(code);
            assert_eq!(key_from_name(&config_name(key)), Some(key));
            assert_eq!(key.picture(), picture);
        }
        for code in FIXED_KEYS {
            assert!(!Key::Board(code).can_be_bound());
        }
        assert!(Key::Board(KeyCode::Delete).can_be_bound());
        assert!(!Key::Board(KeyCode::F11).can_be_bound());
        assert_eq!(
            key_from_name("mouseback"),
            Some(Key::Mouse(MouseButton::Back))
        );
    }
}
