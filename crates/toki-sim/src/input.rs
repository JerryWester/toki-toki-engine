//! Per-player, per-tick input: the only thing that crosses the network.
//!
//! Rollback netcode sends each player's input for every tick and re-simulates
//! when a late input arrives, so the input must be small, fixed-size and
//! bit-exact. Analog values are quantized here, before they reach the sim,
//! instead of being carried as `f32`.

use glam::Vec3;

use crate::math;

/// Pad button bits: what a device reports, before any game meaning. This
/// is what [`PlayerInput::buttons`] carries; [`crate::pad::PadLayout`] turns
/// them into [`buttons`] inside the sim. Names follow a standard gamepad
/// (south = A on Xbox, Cross on PlayStation).
pub mod pad {
    pub const SOUTH: u32 = 1 << 0;
    pub const EAST: u32 = 1 << 1;
    pub const WEST: u32 = 1 << 2;
    pub const NORTH: u32 = 1 << 3;
    pub const LB: u32 = 1 << 4;
    pub const RB: u32 = 1 << 5;
    pub const LT: u32 = 1 << 6;
    pub const RT: u32 = 1 << 7;
    /// Left stick click.
    pub const LS: u32 = 1 << 8;
    /// Right stick click.
    pub const RS: u32 = 1 << 9;
    pub const DPAD_UP: u32 = 1 << 10;
    pub const DPAD_DOWN: u32 = 1 << 11;
    pub const DPAD_LEFT: u32 = 1 << 12;
    pub const DPAD_RIGHT: u32 = 1 << 13;
    pub const START: u32 = 1 << 14;
    pub const SELECT: u32 = 1 << 15;
    /// Buttons a standard pad does not have: keyboard keys.
    pub const EXTRA1: u32 = 1 << 16;
    pub const EXTRA2: u32 = 1 << 17;
    pub const EXTRA3: u32 = 1 << 18;
    pub const EXTRA4: u32 = 1 << 19;

    pub const ALL: u32 = (1 << 20) - 1;

    /// The grip buttons on the back of a pad, by the Steam Deck's names. The
    /// sim never gets them: the player's own bindings turn them into others.
    pub const L4: u32 = 1 << 20;
    pub const R4: u32 = 1 << 21;
    pub const L5: u32 = 1 << 22;
    pub const R5: u32 = 1 << 23;
}

/// BCM button bits: `BcmButtonBit` from `XG::Game::Battle::Command`
/// (mirrored in `toki_formats::bcm::button_bits`). `Command`'s input ring
/// stores these after the pad layout has resolved them.
///
/// The decomp's `Command.h` calls `0x20` guard, `0x40` step, `0x200000`
/// boost dash and `0x400000` dash. How `MobStateShareBase` uses the queries
/// says otherwise (`CanEnterGuard` reads `0x40`, `CanEnterBoostDash` reads
/// `0x20`, `CanEnterFall` reads `0x200000`), and XV2-Tools' `ButtonInput`
/// agrees, so the names here follow the states. There is no step bit: a
/// short tap of boost turns the boost dash start into a step
/// (`MobShareStateBoostDash::OnUpdate`).
pub mod buttons {
    pub const LIGHT: u32 = 0x0000_0001;
    pub const HEAVY: u32 = 0x0000_0002;
    pub const KIBLAST: u32 = 0x0000_0004;
    pub const JUMP: u32 = 0x0000_0008;
    pub const SKILL_MOD: u32 = 0x0000_0010;
    /// Boost (LT): boost dash when held with the stick, step when tapped.
    pub const BOOST: u32 = 0x0000_0020;
    pub const GUARD: u32 = 0x0000_0040;
    pub const SUPER1: u32 = 0x0000_0100;
    pub const SUPER2: u32 = 0x0000_0200;
    pub const SUPER3: u32 = 0x0000_0400;
    pub const SUPER4: u32 = 0x0000_0800;
    pub const ULT1: u32 = 0x0000_1000;
    pub const ULT2: u32 = 0x0000_2000;
    /// The decomp's `Command.h` has the names of these two the other way
    /// around; `Command`'s slot table and `Mob::CanUseSkill` say otherwise.
    pub const AWOKEN: u32 = 0x0000_4000;
    pub const EVASIVE: u32 = 0x0000_8000;
    /// The decomp's `Command.h` has the names of these two the other way
    /// around too: the exe gives slot 9 the key "Cycle Target" and slot 10
    /// "Lock On" (0x1401fb260).
    pub const SWITCH_TARGET: u32 = 0x0008_0000;
    pub const LOCK_ON: u32 = 0x0010_0000;
    pub const DESCEND: u32 = 0x0020_0000;
    /// XV2-Tools: `DragonRadar`.
    pub const RADAR: u32 = 0x0040_0000;
    pub const ASCEND: u32 = 0x0080_0000;
    pub const ULT_MOD: u32 = 0x0100_0000;

    /// Not a BCM bit: the scouter's button in [`crate::PadLayout::passthrough`].
    pub const SCOUTER: u32 = 0x0200_0000;

    /// Virtual: face button of the active skill slot (`BCM_BTN_ACTIVE_FACE`).
    /// Never set in raw input; only appears in BCM entry masks.
    pub const ACTIVE_FACE: u32 = 0x0001_0000;
    pub const ACTIVE_SUPER: u32 = 0x0002_0000;
    pub const ACTIVE_ULT: u32 = 0x0004_0000;

    /// Bits `Command::vf03`'s pad slots can set. The rest of the mask is
    /// virtual (`SUPER*`, `ULT*`, `ACTIVE_*`) or the ring's internal
    /// consumed flag.
    pub const PAD_MASK: u32 = LIGHT
        | HEAVY
        | KIBLAST
        | JUMP
        | SKILL_MOD
        | BOOST
        | GUARD
        | LOCK_ON
        | SWITCH_TARGET
        | DESCEND
        | RADAR
        | ASCEND
        | ULT_MOD;
}

/// One player's input for one 60 Hz tick. Eight bytes on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PlayerInput {
    /// [`pad`] bits held this tick (not BCM bits: the player's
    /// [`crate::pad::PadLayout`] maps them).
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

    /// The bits of [`Self::buttons`] that hold the pick, above all buttons.
    const PICK_SHIFT: u32 = 24;
    const PICK_MASK: u32 = 0xf << Self::PICK_SHIFT;

    /// Asks for the fighter with this index as the lock-on target. Which one
    /// that is depends on what the player sees, so their machine has to say.
    pub fn with_pick(mut self, fighter: Option<usize>) -> Self {
        let number = fighter.filter(|&f| f < 15).map_or(0, |f| f as u32 + 1);
        self.buttons = self.buttons & !Self::PICK_MASK | number << Self::PICK_SHIFT;
        self
    }

    /// The fighter that [`Self::with_pick`] asked for.
    pub fn pick(&self) -> Option<usize> {
        ((self.buttons & Self::PICK_MASK) >> Self::PICK_SHIFT)
            .checked_sub(1)
            .map(|f| f as usize)
    }

    pub fn held(&self, bits: u32) -> bool {
        self.buttons & bits != 0
    }

    /// Whether a button is held or the stick is tilted.
    pub fn is_touched(&self) -> bool {
        self.buttons != 0 || (self.stick_x, self.stick_y) != (0, 0)
    }

    /// Stick in pad space as `(x, z)` in `[-1, 1]` (`CommandPad::m_stick100`).
    pub fn pad_stick(&self) -> (f32, f32) {
        (self.stick_x as f32 / 127.0, self.stick_y as f32 / 127.0)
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
            buttons: pad::WEST | pad::LT | pad::EXTRA4,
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
