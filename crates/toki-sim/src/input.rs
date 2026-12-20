//! Per-player, per-tick input: the only thing that crosses the network.
//!
//! Rollback netcode sends each player's input for every tick and re-simulates
//! when a late input arrives, so the input must be small, fixed-size and
//! bit-exact. Analog values are quantized here, before they reach the sim,
//! instead of being carried as `f32`.

use glam::Vec3;

use crate::math;

/// Button bits. These are `BcmButtonBit` from `XG::Game::Battle::Command`
/// (mirrored in `toki_formats::bcm::button_bits`), so the Command port can
/// test BCM entries against `PlayerInput::buttons` directly.
pub mod buttons {
    pub const LIGHT: u32 = 0x0000_0001;
    pub const HEAVY: u32 = 0x0000_0002;
    pub const KIBLAST: u32 = 0x0000_0004;
    pub const JUMP: u32 = 0x0000_0008;
    pub const SKILL_MOD: u32 = 0x0000_0010;
    pub const GUARD: u32 = 0x0000_0020;
    pub const STEP: u32 = 0x0000_0040;
    pub const SUPER1: u32 = 0x0000_0100;
    pub const SUPER2: u32 = 0x0000_0200;
    pub const SUPER3: u32 = 0x0000_0400;
    pub const SUPER4: u32 = 0x0000_0800;
    pub const ULT1: u32 = 0x0000_1000;
    pub const ULT2: u32 = 0x0000_2000;
    pub const EVASIVE: u32 = 0x0000_4000;
    pub const AWOKEN: u32 = 0x0000_8000;
    pub const LOCK_ON: u32 = 0x0008_0000;
    pub const SWITCH_TARGET: u32 = 0x0010_0000;
    pub const BOOST_DASH: u32 = 0x0020_0000;
    pub const DASH: u32 = 0x0040_0000;
    pub const ASCEND: u32 = 0x0080_0000;
    pub const ULT_MOD: u32 = 0x0100_0000;
    /// Not a BCM bit: placeholder descend until the Command port settles the
    /// real descend input. Kept in the high byte, which BCM leaves unused.
    pub const DESCEND: u32 = 0x8000_0000;
}

/// One player's input for one 60 Hz tick. Eight bytes on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PlayerInput {
    /// [`buttons`] bits held this tick.
    pub buttons: u32,
    /// Left stick, `-127..=127`: `+x` right, `+y` forward (camera-relative).
    pub stick_x: i8,
    pub stick_y: i8,
    /// Yaw of the camera the stick is relative to, as a 16-bit binary angle
    /// (`0` = `+Z`, `0x4000` = `+X`). Each player's camera is local to their
    /// machine, so the direction it implies has to travel with the input.
    pub camera_yaw: u16,
}

impl PlayerInput {
    pub const WIRE_SIZE: usize = 8;

    pub fn held(&self, bits: u32) -> bool {
        self.buttons & bits != 0
    }

    /// Quantizes an analog stick value in `[-1, 1]` to the wire format.
    pub fn quantize_axis(v: f32) -> i8 {
        (v.clamp(-1.0, 1.0) * 127.0).round() as i8
    }

    /// Stick as a world-space horizontal direction (length `<= 1`), rotated by
    /// [`Self::camera_yaw`]. Left-handed: `+X` right, `+Z` forward.
    pub fn world_stick(&self) -> Vec3 {
        let x = self.stick_x as f32 / 127.0;
        let y = self.stick_y as f32 / 127.0;
        let (s, c) = math::sin_cos(math::bam16_to_radians(self.camera_yaw));
        let forward = Vec3::new(s, 0.0, c);
        let right = Vec3::new(c, 0.0, -s);
        (right * x + forward * y).clamp_length_max(1.0)
    }

    pub fn to_bytes(self) -> [u8; Self::WIRE_SIZE] {
        let mut out = [0u8; Self::WIRE_SIZE];
        out[0..4].copy_from_slice(&self.buttons.to_le_bytes());
        out[4] = self.stick_x as u8;
        out[5] = self.stick_y as u8;
        out[6..8].copy_from_slice(&self.camera_yaw.to_le_bytes());
        out
    }

    pub fn from_bytes(b: [u8; Self::WIRE_SIZE]) -> Self {
        Self {
            buttons: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            stick_x: b[4] as i8,
            stick_y: b[5] as i8,
            camera_yaw: u16::from_le_bytes([b[6], b[7]]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_round_trip() {
        let i = PlayerInput {
            buttons: buttons::LIGHT | buttons::BOOST_DASH | buttons::DESCEND,
            stick_x: -127,
            stick_y: 64,
            camera_yaw: 0xbeef,
        };
        assert_eq!(PlayerInput::from_bytes(i.to_bytes()), i);
    }

    #[test]
    fn stick_is_camera_relative() {
        let fwd = PlayerInput {
            stick_y: 127,
            ..Default::default()
        };
        assert!((fwd.world_stick() - Vec3::Z).length() < 1e-6);
        let turned = PlayerInput {
            stick_y: 127,
            camera_yaw: 0x4000,
            ..Default::default()
        };
        assert!((turned.world_stick() - Vec3::X).length() < 1e-6);
        let right = PlayerInput {
            stick_x: 127,
            ..Default::default()
        };
        assert!((right.world_stick() - Vec3::X).length() < 1e-6);
    }
}
