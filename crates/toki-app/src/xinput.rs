//! XInput pads (Windows). XV2 reads its pads through XInput too, and the
//! layout is always the same. gilrs guesses it for pads that Windows Gaming
//! Input does not recognize, and can mix up the right stick and triggers.

use toki_sim::input::pad;

use crate::controls::{DeviceState, STICK_DEADZONE};

/// `XINPUT_GAMEPAD`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct PadReading {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    left: [i16; 2],
    right: [i16; 2],
}

/// `XINPUT_GAMEPAD_TRIGGER_THRESHOLD`.
const TRIGGER_PRESSED: u8 = 30;

/// `XINPUT_GAMEPAD_*` bits.
const BUTTONS: [(u16, u32); 14] = [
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

impl PadReading {
    fn device_state(&self) -> DeviceState {
        let mut buttons = 0;
        for (from, to) in BUTTONS {
            if self.buttons & from != 0 {
                buttons |= to;
            }
        }
        if self.left_trigger > TRIGGER_PRESSED {
            buttons |= pad::LT;
        }
        if self.right_trigger > TRIGGER_PRESSED {
            buttons |= pad::RT;
        }
        DeviceState {
            buttons,
            stick: tilt(self.left),
            look: tilt(self.right),
        }
    }
}

fn tilt([x, y]: [i16; 2]) -> (f32, f32) {
    let part = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
    let (x, y) = (part(x), part(y));
    if x * x + y * y < STICK_DEADZONE * STICK_DEADZONE {
        (0.0, 0.0)
    } else {
        (x, y)
    }
}

#[cfg(windows)]
pub use device::XInput;

#[cfg(windows)]
mod device {
    use super::*;

    /// `XINPUT_STATE`.
    #[repr(C)]
    #[derive(Default)]
    struct State {
        packet: u32,
        pad: PadReading,
    }

    #[link(name = "xinput9_1_0", kind = "raw-dylib")]
    unsafe extern "system" {
        fn XInputGetState(user: u32, state: *mut State) -> u32;
    }

    const USERS: u32 = 4;
    /// Asking for a pad that is not there is slow, so it is done about once
    /// a second.
    const SEARCH_POLLS: u32 = 60;

    /// The first connected XInput pad.
    #[derive(Default)]
    pub struct XInput {
        user: Option<u32>,
        wait: u32,
    }

    impl XInput {
        pub fn poll(&mut self) -> Option<DeviceState> {
            if let Some(user) = self.user {
                if let Some(reading) = read(user) {
                    return Some(reading.device_state());
                }
                log::info!("XInput pad {user} disconnected");
                self.user = None;
                self.wait = 0;
            }
            if self.wait > 0 {
                self.wait -= 1;
                return None;
            }
            let found = (0..USERS).find_map(|user| Some((user, read(user)?)));
            let Some((user, reading)) = found else {
                self.wait = SEARCH_POLLS;
                return None;
            };
            log::info!("using XInput pad {user}");
            self.user = Some(user);
            Some(reading.device_state())
        }
    }

    fn read(user: u32) -> Option<PadReading> {
        let mut state = State::default();
        // SAFETY: `State` has the layout of `XINPUT_STATE`, and the function
        // only writes to it during the call.
        let error = unsafe { XInputGetState(user, &mut state) };
        (error == 0).then_some(state.pad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_stick_and_triggers_stay_apart() {
        let up = PadReading {
            right: [0, i16::MAX],
            ..Default::default()
        };
        assert_eq!(up.device_state().look, (0.0, 1.0));
        let left = PadReading {
            right: [i16::MIN, 0],
            ..Default::default()
        };
        assert_eq!(left.device_state().look, (-1.0, 0.0));
        let trigger = PadReading {
            right_trigger: 255,
            ..Default::default()
        };
        let s = trigger.device_state();
        assert_eq!(
            (s.buttons, s.look, s.stick),
            (pad::RT, (0.0, 0.0), (0.0, 0.0))
        );
    }

    #[test]
    fn small_tilts_and_pulls_do_nothing() {
        let s = PadReading {
            left_trigger: 30,
            left: [3000, -3000],
            buttons: 0x1000 | 0x0200,
            ..Default::default()
        }
        .device_state();
        assert_eq!(s.stick, (0.0, 0.0));
        assert_eq!(s.buttons, pad::SOUTH | pad::RB);
    }
}
