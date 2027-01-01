//! Reads the gamepad into a [`DeviceState`].
//!
//! [sdl3-cc-rs](https://github.com/JerryWester/sdl3-cc-rs), a port of SDL3's
//! controller code to Rust, reads all pads on all systems, with their grip
//! buttons. Only Steam's virtual pad on Windows goes through [`crate::xinput`].

use sdl3_cc_rs::{Axis, Button, Gamepad, GamepadId};
use toki_sim::input::pad;

use crate::controls::DeviceState;

/// The port's first pair of paddles is the upper one: L4 and R4 beside the
/// bumpers of the Ultimate 2, whose PL and PR are the second.
const BUTTONS: [(Button, u32); 18] = [
    (Button::South, pad::SOUTH),
    (Button::East, pad::EAST),
    (Button::West, pad::WEST),
    (Button::North, pad::NORTH),
    (Button::LeftShoulder, pad::LB),
    (Button::RightShoulder, pad::RB),
    (Button::LeftStick, pad::LS),
    (Button::RightStick, pad::RS),
    (Button::DpadUp, pad::DPAD_UP),
    (Button::DpadDown, pad::DPAD_DOWN),
    (Button::DpadLeft, pad::DPAD_LEFT),
    (Button::DpadRight, pad::DPAD_RIGHT),
    (Button::Start, pad::START),
    (Button::Back, pad::SELECT),
    (Button::LeftPaddle1, pad::L4),
    (Button::RightPaddle1, pad::R4),
    (Button::LeftPaddle2, pad::L5),
    (Button::RightPaddle2, pad::R5),
];

const TRIGGERS: [(Axis, u32); 2] = [(Axis::LeftTrigger, pad::LT), (Axis::RightTrigger, pad::RT)];

/// The first connected pad.
pub struct Gamepads {
    /// Steam's virtual pad, see [`crate::xinput`].
    #[cfg(windows)]
    steam: Option<crate::xinput::XInputPad>,
    port: Option<sdl3_cc_rs::Gamepads>,
    /// The port opens the pads that it finds, and under Steam those are Steam's
    /// to read. So it is started when it is first needed.
    is_started: bool,
    /// The pad of the last reading and its buttons, which a trigger needs, see
    /// [`is_pulled`].
    last: Option<(GamepadId, u32)>,
    /// The pad last reported as one with unknown buttons.
    unknown: Option<GamepadId>,
}

impl Gamepads {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            steam: crate::xinput::is_under_steam().then(Default::default),
            port: None,
            is_started: false,
            last: None,
            unknown: None,
        }
    }

    fn start(&mut self) {
        if std::mem::replace(&mut self.is_started, true) {
            return;
        }
        let port = sdl3_cc_rs::Gamepads::new();
        self.port = port
            .inspect_err(|err| log::warn!("gamepad support unavailable: {err}"))
            .ok();
    }

    /// Reads the pad. Buttons map one to one onto [`pad`] bits; what they do is
    /// up to [`crate::controls::Bindings::pad_state`].
    pub fn poll(&mut self) -> DeviceState {
        #[cfg(windows)]
        if let Some(state) = self.steam.as_mut().and_then(|steam| steam.poll()) {
            return state;
        }
        self.start();
        let Some(port) = &mut self.port else {
            return DeviceState::default();
        };
        port.update();
        // The state says it all, but unread events would pile up.
        while port.next_event().is_some() {}
        // Joysticks, wheels and rare pads only have numbers for their buttons.
        let Some(gamepad) = port.iter().find(|gamepad| gamepad.has_mapping()) else {
            self.last = None;
            let unknown = port.iter().next();
            let id = unknown.map(Gamepad::id);
            if let Some(gamepad) = unknown.filter(|_| self.unknown != id) {
                log::warn!("the buttons of {} are unknown", describe(gamepad));
            }
            self.unknown = id;
            return DeviceState::default();
        };
        let id = gamepad.id();
        let last = self.last.filter(|(last, _)| *last == id);
        if last.is_none() {
            log::info!("using {}", describe(gamepad));
        }
        let state = read(
            |button| gamepad.is_pressed(button),
            |axis| gamepad.axis_f32(axis),
            last.map_or(0, |(_, buttons)| buttons),
        );
        self.last = Some((id, state.buttons));
        state
    }
}

/// A pad for the log.
fn describe(gamepad: &Gamepad) -> String {
    let grips = [
        Button::LeftPaddle1,
        Button::RightPaddle1,
        Button::LeftPaddle2,
        Button::RightPaddle2,
    ];
    let grips = grips.iter().filter(|grip| gamepad.has_button(**grip));
    format!(
        "gamepad {:?} (vendor {:04x}, product {:04x}, {} grip buttons)",
        gamepad.name(),
        gamepad.vendor_id(),
        gamepad.product_id(),
        grips.count(),
    )
}

fn read(
    is_pressed: impl Fn(Button) -> bool,
    axis: impl Fn(Axis) -> f32,
    before: u32,
) -> DeviceState {
    let buttons = BUTTONS.iter().filter(|(button, _)| is_pressed(*button));
    let buttons = buttons.map(|(_, bit)| bit);
    let triggers = TRIGGERS.iter();
    let triggers = triggers.filter(|(trigger, bit)| is_pulled(axis(*trigger), before & bit != 0));
    // The sticks count down as positive.
    DeviceState {
        buttons: buttons
            .chain(triggers.map(|(_, bit)| bit))
            .fold(0, |all, bit| all | bit),
        stick: tilt((axis(Axis::LeftX), -axis(Axis::LeftY))),
        look: tilt((axis(Axis::RightX), -axis(Axis::RightY))),
    }
}

/// A stick's position, with a dead zone around its middle.
pub(crate) fn tilt((x, y): (f32, f32)) -> (f32, f32) {
    const DEADZONE: f32 = 0.15;
    if x * x + y * y < DEADZONE * DEADZONE {
        (0.0, 0.0)
    } else {
        (x, y)
    }
}

/// Whether a trigger counts as held, from 0 to 1. The lower limit
/// is for letting go, so a trigger held near the limit does not flicker.
pub(crate) fn is_pulled(value: f32, was_pulled: bool) -> bool {
    if was_pulled {
        value > 0.65
    } else {
        value >= 0.75
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grips_triggers_and_sticks_are_read() {
        let grips = [Button::LeftPaddle1, Button::RightPaddle2];
        let axis = |axis| match axis {
            // Up, and to the left.
            Axis::LeftY | Axis::RightX => -1.0,
            Axis::RightTrigger => 0.7,
            _ => 0.0,
        };
        let state = read(|button| grips.contains(&button), axis, 0);
        assert_eq!(state.buttons, pad::L4 | pad::R5);
        assert_eq!((state.stick, state.look), ((0.0, 1.0), (-1.0, 0.0)));
        // The trigger stays held at 70 %, but doesn't begin there.
        let state = read(|_| false, axis, pad::RT);
        assert_eq!(state.buttons, pad::RT);
    }

    /// The system tells about devices, and none of them stops the game.
    #[test]
    fn looking_for_pads_works() {
        let mut pads = Gamepads::new();
        pads.start();
        assert!(pads.port.is_some());
        pads.poll();
    }
}
