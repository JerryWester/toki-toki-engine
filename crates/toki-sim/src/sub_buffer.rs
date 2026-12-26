//! What BAC type `0x17` does to how a fighter is drawn: sliced, see-through
//! or tinted (`Chara`'s sub-buffer).
//!
//! It never affects the fight, but every update steps from the values of the
//! last one, so the result depends on every tick since the state began. That
//! is why it lives here, where rollback restores it, and not in the renderer.

use toki_formats::bac::BacTransparency2;

use crate::checksum::{Checksum, StateHasher};

/// The parameters an item moves (`CharaSubBufferDrawParam`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubBufferValues {
    /// Pixels cut out and left in a column (`x`) and a row (`y`):
    /// `[hide_x, hide_y, show_x, show_y]`.
    pub slice: [f32; 4],
    /// Pixels each cell shifts the next one by.
    pub skew: [f32; 2],
    /// Period in rows and brightness of the dimmed stripes.
    pub stripe: [f32; 2],
    /// Colour and opacity.
    pub tint: [f32; 4],
    /// Desaturation, then scale and exponent of the rim glow.
    pub fresnel: [f32; 3],
}

impl Default for SubBufferValues {
    /// `CharaSubBufferDrawParam`'s constructor.
    fn default() -> Self {
        Self {
            slice: [1.0; 4],
            skew: [1.0, 0.0],
            stripe: [0.0, 1.0],
            tint: [1.0; 4],
            fresnel: [0.0, 0.0, 1.0],
        }
    }
}

impl From<&BacTransparency2> for SubBufferValues {
    fn from(item: &BacTransparency2) -> Self {
        Self {
            slice: [item.hide_x, item.hide_y, item.show_x, item.show_y].map(f32::from),
            skew: [item.skew_x, item.skew_y].map(f32::from),
            stripe: [f32::from(item.stripe_period), item.stripe_dim],
            tint: item.tint,
            fresnel: item.fresnel,
        }
    }
}

/// A fighter's sub-buffer: how it is drawn and with which values.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharaSubBuffer {
    /// `Chara::vf133`'s argument: 0 off, 1 see-through, 2 sliced, 3 sliced
    /// with stripes, 4 see-through over the effects, 5 figure.
    pub mode: u8,
    pub values: SubBufferValues,
}

impl CharaSubBuffer {
    /// The highest mode an item can switch to.
    const MAX_MODE: u8 = 5;

    /// `Chara::vf134`: back to normal drawing. Without an active mode the
    /// values stay, so what an item of mode 0 set is still there.
    pub fn clear(&mut self) {
        if self.mode != 0 {
            *self = Self::default();
        }
    }

    /// `MobAction::vf33` (`0x140100b70`) for one item that is active at
    /// `frame`: a step from the current values to the item's, sized to get
    /// there at the item's end.
    pub fn run_item(&mut self, item: &BacTransparency2, frame: f32) {
        let start = f32::from(item.hdr.start_time as u16);
        let duration = f32::from(item.hdr.duration as u16);
        let remaining = (duration - (frame - start)).max(1.0);
        let target = SubBufferValues::from(item);
        let v = &mut self.values;
        let step = |now: &mut [f32], to: &[f32]| {
            for (now, to) in now.iter_mut().zip(to) {
                *now += (to - *now) / remaining;
            }
        };
        step(&mut v.slice, &target.slice);
        step(&mut v.skew, &target.skew);
        step(&mut v.stripe, &target.stripe);
        step(&mut v.tint, &target.tint);
        step(&mut v.fresnel, &target.fresnel);
        // Whole pixels, also for the next step to start from.
        v.slice = v.slice.map(f32::floor);
        v.skew = v.skew.map(f32::floor);
        match item.mode {
            0 => self.clear(),
            mode if mode <= Self::MAX_MODE => self.mode = mode,
            _ => {}
        }
    }
}

impl Checksum for CharaSubBuffer {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { mode, values } = self;
        let SubBufferValues {
            slice,
            skew,
            stripe,
            tint,
            fresnel,
        } = values;
        mode.checksum(h);
        slice[..].checksum(h);
        skew[..].checksum(h);
        stripe[..].checksum(h);
        tint[..].checksum(h);
        fresnel[..].checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::bac::BacItemHeader;

    fn item(start_time: i16, duration: i16, mode: u8, slice: [u8; 4]) -> BacTransparency2 {
        BacTransparency2 {
            hdr: BacItemHeader {
                start_time,
                duration,
                unk04: 0,
                cond_flags: 0,
            },
            mode,
            hide_x: slice[0],
            hide_y: slice[1],
            show_x: slice[2],
            show_y: slice[3],
            skew_x: 0,
            skew_y: 1,
            stripe_period: 1,
            stripe_dim: 0.0,
            tint: [1.0, 1.0, 1.0, 0.5],
            fresnel: [0.0; 3],
            unk30: [0.0; 4],
        }
    }

    #[test]
    fn steps_reach_the_target_at_the_end_and_stay_on_whole_pixels() {
        let mut s = CharaSubBuffer::default();
        // A one-frame item takes its values over at once; mode 0 keeps them.
        s.run_item(&item(0, 1, 0, [0, 2, 1, 30]), 0.0);
        assert_eq!((s.mode, s.values.slice), (0, [0.0, 2.0, 1.0, 30.0]));

        let fade = item(1, 8, 2, [0, 10, 1, 4]);
        // From (2, 30) to (10, 4) in 8 frames, floored after every step.
        let rows: Vec<_> = (1..=8)
            .map(|frame| {
                s.run_item(&fade, frame as f32);
                assert_eq!(s.mode, 2);
                (s.values.slice[1], s.values.slice[3])
            })
            .collect();
        let expected = [
            (3.0, 26.0),
            (4.0, 22.0),
            (5.0, 19.0),
            (6.0, 16.0),
            (7.0, 13.0),
            (8.0, 10.0),
            (9.0, 7.0),
            (10.0, 4.0),
        ];
        assert_eq!(rows, expected);
        assert_eq!(s.values.tint[3], 0.5);
    }

    #[test]
    fn values_only_reset_when_a_mode_was_on() {
        let mut s = CharaSubBuffer::default();
        s.run_item(&item(0, 1, 0, [0, 4, 1, 2]), 0.0);
        s.clear();
        assert_eq!(s.values.slice, [0.0, 4.0, 1.0, 2.0]);
        s.run_item(&item(1, 1, 2, [0, 4, 1, 2]), 1.0);
        s.run_item(&item(2, 1, 0, [0, 4, 1, 2]), 2.0);
        assert_eq!(s, CharaSubBuffer::default());
    }
}
