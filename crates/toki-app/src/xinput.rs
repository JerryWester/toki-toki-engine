//! Gamepads through XInput, for a game that runs under Steam on Windows.
//!
//! With Steam Input, Steam puts a virtual Xbox pad in front of the player's
//! controller by hooking the input functions of Windows. In Windows Gaming
//! Input, which gilrs uses, the real controller can still be listed first, and
//! Windows has no meaning for the buttons of one such as the Steam Controller.
//! In XInput every pad is an Xbox pad, so nothing has to be guessed.

use crate::controls::DeviceState;
use toki_sim::input::pad;

/// What XInput says about a pad, `XINPUT_GAMEPAD`.
#[derive(Clone, Copy, Default)]
struct Reading {
    buttons: u16,
    triggers: (u8, u8),
    left_stick: (i16, i16),
    right_stick: (i16, i16),
}

impl Reading {
    /// The buttons and sticks as the engine has them. `before` are the
    /// buttons of the last reading, which a trigger needs, see [`is_pulled`].
    fn state(self, before: u32) -> DeviceState {
        /// The bits of `XINPUT_GAMEPAD_BUTTON_FLAGS`.
        const MAP: &[(u16, u32)] = &[
            (0x0001, pad::DPAD_UP),
            (0x0002, pad::DPAD_DOWN),
            (0x0004, pad::DPAD_LEFT),
            (0x0008, pad::DPAD_RIGHT),
            (0x0010, pad::START),
            (0x0020, pad::SELECT),
            (0x0040, pad::LS),
            (0x0080, pad::RS),
            (0x0100, pad::LB),
            (0x0200, pad::RB),
            (0x1000, pad::SOUTH),
            (0x2000, pad::EAST),
            (0x4000, pad::WEST),
            (0x8000, pad::NORTH),
        ];
        let held = MAP.iter().filter(|(flag, _)| self.buttons & flag != 0);
        let mut buttons = held.fold(0, |all, (_, bit)| all | bit);
        for (value, bit) in [(self.triggers.0, pad::LT), (self.triggers.1, pad::RT)] {
            if is_pulled(value, before & bit != 0) {
                buttons |= bit;
            }
        }
        let axis = |value: i16| (f32::from(value) / f32::from(i16::MAX)).max(-1.0);
        let stick = |(x, y)| crate::controls::tilt((axis(x), axis(y)));
        DeviceState {
            buttons,
            stick: stick(self.left_stick),
            look: stick(self.right_stick),
        }
    }
}

/// Whether a trigger counts as held. The limits are those of gilrs. The lower
/// one is for letting go, so a trigger held near the limit does not flicker.
fn is_pulled(value: u8, was_pulled: bool) -> bool {
    let value = f32::from(value) / 255.0;
    if was_pulled {
        value > 0.65
    } else {
        value >= 0.75
    }
}

/// Whether Steam started the game, also as a non-Steam game.
#[cfg(windows)]
pub fn is_under_steam() -> bool {
    ["SteamClientLaunch", "SteamGameId", "SteamOverlayGameId"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
}

/// The first connected XInput pad.
#[cfg(windows)]
#[derive(Default)]
pub struct XInputPad {
    slot: Option<u32>,
    /// The buttons of the last reading.
    buttons: u32,
    looked_at: Option<std::time::Instant>,
}

#[cfg(windows)]
impl XInputPad {
    /// Reads the pad, or `None` without one.
    pub fn poll(&mut self) -> Option<DeviceState> {
        if let Some(reading) = self.slot.and_then(read) {
            return Some(self.take(reading));
        }
        if self.slot.take().is_some() {
            log::info!("the XInput gamepad is gone");
            self.buttons = 0;
        }
        // Asking for a pad that is not there is slow, so not in every frame.
        const PAUSE: std::time::Duration = std::time::Duration::from_secs(1);
        if self.looked_at.is_some_and(|then| then.elapsed() < PAUSE) {
            return None;
        }
        self.looked_at = Some(std::time::Instant::now());
        let (slot, reading) = (0..4).find_map(|slot| Some((slot, read(slot)?)))?;
        log::info!("using XInput gamepad {slot}");
        self.slot = Some(slot);
        Some(self.take(reading))
    }

    fn take(&mut self, reading: Reading) -> DeviceState {
        let state = reading.state(self.buttons);
        self.buttons = state.buttons;
        state
    }
}

#[cfg(windows)]
fn read(slot: u32) -> Option<Reading> {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    let mut state = XINPUT_STATE::default();
    // SAFETY: `state` is a valid XINPUT_STATE for the call to fill in.
    let result = unsafe { XInputGetState(slot, &mut state) };
    let pad = state.Gamepad;
    // 0 is ERROR_SUCCESS.
    (result == 0).then_some(Reading {
        buttons: pad.wButtons,
        triggers: (pad.bLeftTrigger, pad.bRightTrigger),
        left_stick: (pad.sThumbLX, pad.sThumbLY),
        right_stick: (pad.sThumbRX, pad.sThumbRY),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_at_rest_holds_nothing() {
        let state = Reading::default().state(0);
        assert_eq!(state.buttons, 0);
        assert_eq!((state.stick, state.look), ((0.0, 0.0), (0.0, 0.0)));
    }

    #[test]
    fn buttons_triggers_and_sticks_are_read() {
        let reading = Reading {
            buttons: 0x1000 | 0x0100,
            triggers: (255, 0),
            left_stick: (0, i16::MAX),
            right_stick: (i16::MIN, 0),
        };
        let state = reading.state(0);
        assert_eq!(state.buttons, pad::SOUTH | pad::LB | pad::LT);
        assert_eq!((state.stick, state.look), ((0.0, 1.0), (-1.0, 0.0)));
    }

    #[test]
    fn a_trigger_is_let_go_below_where_it_was_pulled() {
        assert!(!is_pulled(180, false));
        assert!(is_pulled(192, false));
        assert!(is_pulled(180, true));
        assert!(!is_pulled(160, true));
    }
}
