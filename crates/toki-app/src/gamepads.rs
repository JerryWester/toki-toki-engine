//! Reads the gamepad into a [`DeviceState`].
//!
//! On Windows, [sdl3-cc-rs](https://github.com/JerryWester/sdl3-cc-rs), a port
//! of SDL3's controller code to Rust, reads the pads that it knows, with their
//! grip buttons. gilrs reads all others, and all pads on other systems. Linux
//! builds only have gamepads with the feature `linux-devices`, because gilrs
//! needs libudev.

use crate::controls::DeviceState;

/// The first connected pad.
pub struct Gamepads {
    /// Steam's virtual pad, see [`crate::xinput`].
    #[cfg(windows)]
    steam: Option<crate::xinput::XInputPad>,
    /// Started when it is first needed. It opens the pads that it finds, and
    /// under Steam those are Steam's to read.
    #[cfg(windows)]
    port: Option<through_port::PortPads>,
    #[cfg(has_devices)]
    gilrs: through_gilrs::GilrsPads,
}

impl Gamepads {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            steam: crate::xinput::is_under_steam().then(Default::default),
            #[cfg(windows)]
            port: None,
            #[cfg(has_devices)]
            gilrs: through_gilrs::GilrsPads::new(),
        }
    }

    /// Reads the pad. Buttons map one to one onto
    /// [`pad`](toki_sim::input::pad) bits; what they do is up to
    /// [`crate::controls::Bindings::pad_state`].
    pub fn poll(&mut self) -> DeviceState {
        #[cfg(has_devices)]
        self.gilrs.update();
        #[cfg(windows)]
        {
            if let Some(state) = self.steam.as_mut().and_then(|steam| steam.poll()) {
                return state;
            }
            let port = self.port.get_or_insert_with(through_port::PortPads::new);
            if let Some(state) = port.poll() {
                return state;
            }
        }
        #[cfg(has_devices)]
        return self.gilrs.read();
        #[cfg(not(has_devices))]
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

/// Whether a trigger counts as held, from 0 to 1. The limits are those of
/// gilrs. The lower one is for letting go, so a trigger held near the limit
/// does not flicker.
#[cfg(any(windows, test))]
pub(crate) fn is_pulled(value: f32, was_pulled: bool) -> bool {
    if was_pulled {
        value > 0.65
    } else {
        value >= 0.75
    }
}

#[cfg(windows)]
mod through_port {
    use sdl3_cc_rs::{Axis, Button, GamepadId, Gamepads};
    use toki_sim::input::pad;

    use super::{is_pulled, tilt};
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

    const TRIGGERS: [(Axis, u32); 2] =
        [(Axis::LeftTrigger, pad::LT), (Axis::RightTrigger, pad::RT)];

    pub struct PortPads {
        gamepads: Option<Gamepads>,
        /// The pad of the last reading and its buttons, which a trigger needs,
        /// see [`is_pulled`].
        last: Option<(GamepadId, u32)>,
    }

    impl PortPads {
        pub fn new() -> Self {
            let gamepads = Gamepads::new();
            let gamepads =
                gamepads.inspect_err(|err| log::warn!("sdl3-cc-rs can't look for gamepads: {err}"));
            Self {
                gamepads: gamepads.ok(),
                last: None,
            }
        }

        /// Reads the first pad that the port knows, or `None` without one.
        pub fn poll(&mut self) -> Option<DeviceState> {
            let gamepads = self.gamepads.as_mut()?;
            gamepads.update();
            // The state says it all, but unread events would pile up.
            while gamepads.next_event().is_some() {}
            let Some(gamepad) = gamepads.iter().next() else {
                self.last = None;
                return None;
            };
            let id = gamepad.id();
            let last = self.last.filter(|(last, _)| *last == id);
            if last.is_none() {
                let grips = [
                    Button::LeftPaddle1,
                    Button::RightPaddle1,
                    Button::LeftPaddle2,
                    Button::RightPaddle2,
                ];
                log::info!(
                    "using gamepad {:?} through sdl3-cc-rs (vendor {:04x}, product {:04x}, {} grip buttons)",
                    gamepad.name(),
                    gamepad.vendor_id(),
                    gamepad.product_id(),
                    grips
                        .iter()
                        .filter(|grip| gamepad.has_button(**grip))
                        .count(),
                );
            }
            let before = last.map_or(0, |(_, buttons)| buttons);
            let state = read(
                |button| gamepad.is_pressed(button),
                |axis| gamepad.axis_f32(axis),
                before,
            );
            self.last = Some((id, state.buttons));
            Some(state)
        }
    }

    fn read(
        is_pressed: impl Fn(Button) -> bool,
        axis: impl Fn(Axis) -> f32,
        before: u32,
    ) -> DeviceState {
        let buttons = BUTTONS.iter().filter(|(button, _)| is_pressed(*button));
        let buttons = buttons.map(|(_, bit)| bit);
        let triggers = TRIGGERS.iter();
        let triggers =
            triggers.filter(|(trigger, bit)| is_pulled(axis(*trigger), before & bit != 0));
        // The sticks count down as positive.
        DeviceState {
            buttons: buttons
                .chain(triggers.map(|(_, bit)| bit))
                .fold(0, |all, bit| all | bit),
            stick: tilt((axis(Axis::LeftX), -axis(Axis::LeftY))),
            look: tilt((axis(Axis::RightX), -axis(Axis::RightY))),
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

        /// Windows tells about devices, and none of them stops the game.
        #[test]
        fn looking_for_pads_works() {
            let mut pads = PortPads::new();
            assert!(pads.gamepads.is_some());
            pads.poll();
        }
    }
}

#[cfg(has_devices)]
mod through_gilrs {
    use gilrs::ev::filter::{Filter, axis_dpad_to_button};
    use gilrs::{Axis, Button};
    use toki_sim::input::pad;

    use super::tilt;
    use crate::controls::DeviceState;

    const BUTTONS: [(Button, u32); 16] = [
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

    pub struct GilrsPads {
        gilrs: Option<gilrs::Gilrs>,
        /// The pad last written to the log.
        reported: Option<gilrs::GamepadId>,
    }

    impl GilrsPads {
        pub fn new() -> Self {
            // Without the default filters: they treat a right stick and a
            // trigger that a wrong mapping calls one stick as a pair.
            let gilrs = gilrs::GilrsBuilder::new()
                .with_default_filters(false)
                .set_update_state(false)
                .build();
            let gilrs = gilrs.inspect_err(|err| log::warn!("gamepad support unavailable: {err}"));
            Self {
                gilrs: gilrs.ok(),
                reported: None,
            }
        }

        /// Takes in what has happened. Without this, events pile up.
        pub fn update(&mut self) {
            let Some(gilrs) = &mut self.gilrs else {
                return;
            };
            while let Some(event) = gilrs.next_event().filter_ev(&axis_dpad_to_button, gilrs) {
                gilrs.update(&event);
            }
        }

        /// The state of the first connected pad.
        pub fn read(&mut self) -> DeviceState {
            let Some(gilrs) = &self.gilrs else {
                return DeviceState::default();
            };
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
            let pressed = BUTTONS.iter().filter(|(button, _)| gp.is_pressed(*button));
            DeviceState {
                buttons: pressed.fold(0, |all, (_, bit)| all | bit),
                stick: tilt((gp.value(Axis::LeftStickX), gp.value(Axis::LeftStickY))),
                look: tilt((gp.value(Axis::RightStickX), gp.value(Axis::RightStickY))),
            }
        }
    }

    /// Whether gilrs only numbers the pad's buttons and guesses what they are:
    /// Windows doesn't take it for an Xbox pad and gilrs's table lacks it.
    fn is_guessed(pad: &gilrs::Gamepad) -> bool {
        cfg!(windows)
            && pad.uuid() != [0; 16]
            && pad.mapping_source() != gilrs::MappingSource::SdlMappings
    }

    /// A real Steam Controller. Guessing its buttons can leave some held for good.
    fn is_unreadable(pad: &gilrs::Gamepad) -> bool {
        const VALVE: u16 = 0x28de;
        is_guessed(pad) && pad.vendor_id() == Some(VALVE)
    }
}
