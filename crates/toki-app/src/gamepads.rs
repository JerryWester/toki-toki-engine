//! Reads the gamepad into a [`DeviceState`].
//!
//! Native builds use SDL, which talks to many pads itself and so also gets the
//! grip buttons that the systems' own interfaces leave out: the Steam Deck's,
//! the 8BitDo Ultimate 2's, the Xbox Elite's and others. Browsers have the
//! Gamepad API through gilrs, without grip buttons.

use toki_sim::input::pad;

use crate::controls::DeviceState;

#[cfg(not(target_arch = "wasm32"))]
pub use native::Gamepads;
#[cfg(target_arch = "wasm32")]
pub use web::Gamepads;

/// A stick, or its rest position if it is hardly tilted.
fn tilt((x, y): (f32, f32)) -> (f32, f32) {
    const DEADZONE: f32 = 0.15;
    if x * x + y * y < DEADZONE * DEADZONE {
        (0.0, 0.0)
    } else {
        (x, y)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::ffi::CStr;
    use std::ptr;

    use sdl3_sys::everything::*;

    use super::*;

    const BUTTONS: [(SDL_GamepadButton, u32); 18] = [
        (SDL_GAMEPAD_BUTTON_SOUTH, pad::SOUTH),
        (SDL_GAMEPAD_BUTTON_EAST, pad::EAST),
        (SDL_GAMEPAD_BUTTON_WEST, pad::WEST),
        (SDL_GAMEPAD_BUTTON_NORTH, pad::NORTH),
        (SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, pad::LB),
        (SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER, pad::RB),
        (SDL_GAMEPAD_BUTTON_LEFT_STICK, pad::LS),
        (SDL_GAMEPAD_BUTTON_RIGHT_STICK, pad::RS),
        (SDL_GAMEPAD_BUTTON_DPAD_UP, pad::DPAD_UP),
        (SDL_GAMEPAD_BUTTON_DPAD_DOWN, pad::DPAD_DOWN),
        (SDL_GAMEPAD_BUTTON_DPAD_LEFT, pad::DPAD_LEFT),
        (SDL_GAMEPAD_BUTTON_DPAD_RIGHT, pad::DPAD_RIGHT),
        (SDL_GAMEPAD_BUTTON_START, pad::START),
        (SDL_GAMEPAD_BUTTON_BACK, pad::SELECT),
        // On the Ultimate 2 the first pair is L4 and R4 beside the bumpers, the
        // second PL and PR on the back.
        (SDL_GAMEPAD_BUTTON_LEFT_PADDLE1, pad::L4),
        (SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1, pad::R4),
        (SDL_GAMEPAD_BUTTON_LEFT_PADDLE2, pad::L5),
        (SDL_GAMEPAD_BUTTON_RIGHT_PADDLE2, pad::R5),
    ];

    const TRIGGERS: [(SDL_GamepadAxis, u32); 2] = [
        (SDL_GAMEPAD_AXIS_LEFT_TRIGGER, pad::LT),
        (SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, pad::RT),
    ];
    /// How far a trigger is pulled when it counts as pressed.
    const TRIGGER_PRESSED: f32 = 0.5;

    pub struct Gamepads {
        is_ready: bool,
        /// The pad in use, or null. SDL's functions take null as a pad on
        /// which nothing is pressed.
        open: *mut SDL_Gamepad,
    }

    impl Gamepads {
        /// Has to be called on the main thread, as everything here.
        pub fn new() -> Self {
            // SAFETY: the strings end with a null, and SDL copies them.
            let is_ready = unsafe {
                // SDL would take Ctrl+C in a terminal as an event for itself.
                SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, c"1".as_ptr());
                SDL_SetHint(SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, c"1".as_ptr());
                SDL_SetMainReady();
                SDL_InitSubSystem(SDL_INIT_GAMEPAD)
            };
            if !is_ready {
                log::warn!("gamepad support unavailable: {}", error());
            }
            Self {
                is_ready,
                open: ptr::null_mut(),
            }
        }

        /// Reads the first connected pad, until it is unplugged. Buttons map
        /// one to one onto [`pad`] bits; what they do is up to
        /// [`crate::controls::Bindings::pad_state`].
        pub fn poll(&mut self) -> DeviceState {
            if !self.is_ready {
                return DeviceState::default();
            }
            // SAFETY: SDL is ready, and `open` is null or a pad that only this
            // struct closes.
            unsafe {
                SDL_UpdateGamepads();
                // Nobody reads the events, which would pile up.
                SDL_FlushEvents(SDL_EVENT_FIRST.into(), SDL_EVENT_LAST.into());
                if !self.open.is_null() && !SDL_GamepadConnected(self.open) {
                    log::info!("the gamepad was disconnected");
                    SDL_CloseGamepad(self.open);
                    self.open = ptr::null_mut();
                }
                if self.open.is_null() {
                    self.open = open_first();
                }
                if self.open.is_null() {
                    return DeviceState::default();
                }
                read(self.open)
            }
        }
    }

    impl Drop for Gamepads {
        fn drop(&mut self) {
            if self.is_ready {
                // SAFETY: as in `poll`; closing null does nothing.
                unsafe {
                    SDL_CloseGamepad(self.open);
                    SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
                }
            }
        }
    }

    fn error() -> String {
        // SAFETY: SDL's error is always a string, of this thread.
        let text = unsafe { CStr::from_ptr(SDL_GetError()) };
        text.to_string_lossy().into_owned()
    }

    /// Opens the first pad there is, or returns null.
    ///
    /// # Safety
    /// SDL's gamepads have to be initialized.
    unsafe fn open_first() -> *mut SDL_Gamepad {
        // SAFETY: the list has `count` ids and is ours to free.
        unsafe {
            let mut count = 0;
            let list = SDL_GetGamepads(&mut count);
            if list.is_null() {
                return ptr::null_mut();
            }
            let ids = std::slice::from_raw_parts(list, count as usize).to_vec();
            SDL_free(list.cast());
            let mut pads = ids.into_iter().map(|id| SDL_OpenGamepad(id));
            let Some(open) = pads.find(|pad| !pad.is_null()) else {
                return ptr::null_mut();
            };
            let name = SDL_GetGamepadName(open);
            let name = match name.is_null() {
                true => "without a name".into(),
                false => CStr::from_ptr(name).to_string_lossy(),
            };
            let grips = BUTTONS.iter().filter(|(button, bit)| {
                bit & (pad::L4 | pad::R4 | pad::L5 | pad::R5) != 0
                    && SDL_GamepadHasButton(open, *button)
            });
            log::info!(
                "using gamepad {name} (vendor {:04x}, product {:04x}, {} grip buttons)",
                SDL_GetGamepadVendor(open),
                SDL_GetGamepadProduct(open),
                grips.count(),
            );
            open
        }
    }

    /// # Safety
    /// `open` has to be an open pad.
    unsafe fn read(open: *mut SDL_Gamepad) -> DeviceState {
        // SAFETY: the pad is open.
        let is_down = |button| unsafe { SDL_GetGamepadButton(open, button) };
        // SAFETY: the pad is open.
        let axis = |axis| f32::from(unsafe { SDL_GetGamepadAxis(open, axis) }) / 32767.0;
        let buttons = BUTTONS.iter().filter(|(button, _)| is_down(*button));
        let triggers = (TRIGGERS.iter()).filter(|(trigger, _)| axis(*trigger) > TRIGGER_PRESSED);
        let bits = buttons.map(|(_, bit)| bit);
        let bits = bits.chain(triggers.map(|(_, bit)| bit));
        // SDL's sticks count down as positive.
        DeviceState {
            buttons: bits.fold(0, |all, bit| all | bit),
            stick: tilt((axis(SDL_GAMEPAD_AXIS_LEFTX), -axis(SDL_GAMEPAD_AXIS_LEFTY))),
            look: tilt((
                axis(SDL_GAMEPAD_AXIS_RIGHTX),
                -axis(SDL_GAMEPAD_AXIS_RIGHTY),
            )),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// SDL's own virtual pad has every button that a mapping can name.
        #[test]
        fn reads_a_pad_with_grip_buttons() {
            let mut gamepads = Gamepads::new();
            assert!(gamepads.is_ready, "{}", error());
            // SAFETY: SDL is ready, and the pad stays until it is detached.
            unsafe {
                let desc = SDL_VirtualJoystickDesc {
                    r#type: SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16,
                    naxes: SDL_GAMEPAD_AXIS_COUNT.0 as u16,
                    nbuttons: SDL_GAMEPAD_BUTTON_COUNT.0 as u16,
                    ..SDL_VirtualJoystickDesc::default()
                };
                let id = SDL_AttachVirtualJoystick(&desc);
                assert_ne!(id.0, 0, "{}", error());
                let joystick = SDL_OpenJoystick(id);

                // The triggers rest at the lowest value.
                for (trigger, _) in TRIGGERS {
                    SDL_SetJoystickVirtualAxis(joystick, trigger.0, i16::MIN);
                }
                assert_eq!(gamepads.poll().buttons, 0);
                for (button, bit) in BUTTONS {
                    SDL_SetJoystickVirtualButton(joystick, button.0, true);
                    assert_eq!(gamepads.poll().buttons, bit, "button {}", button.0);
                    SDL_SetJoystickVirtualButton(joystick, button.0, false);
                }
                for (trigger, bit) in TRIGGERS {
                    SDL_SetJoystickVirtualAxis(joystick, trigger.0, i16::MAX);
                    assert_eq!(gamepads.poll().buttons, bit, "trigger {}", trigger.0);
                    SDL_SetJoystickVirtualAxis(joystick, trigger.0, i16::MIN);
                }
                // Up and to the right.
                SDL_SetJoystickVirtualAxis(joystick, SDL_GAMEPAD_AXIS_LEFTY.0, -32767);
                SDL_SetJoystickVirtualAxis(joystick, SDL_GAMEPAD_AXIS_RIGHTX.0, 32767);
                let state = gamepads.poll();
                assert_eq!((state.stick, state.look), ((0.0, 1.0), (1.0, 0.0)));

                SDL_CloseJoystick(joystick);
                SDL_DetachVirtualJoystick(id);
                assert_eq!(gamepads.poll().stick, (0.0, 0.0));
                assert!(gamepads.open.is_null());
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use gilrs::ev::filter::{Filter, axis_dpad_to_button};
    use gilrs::{Axis, Button};

    use super::*;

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

    pub struct Gamepads {
        gilrs: Option<gilrs::Gilrs>,
        /// The pad last written to the log.
        reported: Option<gilrs::GamepadId>,
    }

    impl Gamepads {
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

        /// Reads the first connected pad. Buttons map one to one onto [`pad`]
        /// bits; what they do is up to [`crate::controls::Bindings::pad_state`].
        pub fn poll(&mut self) -> DeviceState {
            let Some(gilrs) = &mut self.gilrs else {
                return DeviceState::default();
            };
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
            let pressed = BUTTONS.iter().filter(|(button, _)| gp.is_pressed(*button));
            DeviceState {
                buttons: pressed.fold(0, |all, (_, bit)| all | bit),
                stick: tilt((gp.value(Axis::LeftStickX), gp.value(Axis::LeftStickY))),
                look: tilt((gp.value(Axis::RightStickX), gp.value(Axis::RightStickY))),
            }
        }
    }
}
