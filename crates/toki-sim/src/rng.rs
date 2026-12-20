//! Port of `XG::Eva::EmRandom` (xgcore), the game's per-object random source.
//!
//! See `dbxv2_slop_decomp/src/xgcore/Eva/EmRandom.cpp`: a 32-bit LCG with the
//! Numerical Recipes constants whose result is rotated left by 16 bits. Every
//! `Mob` owns two of these, so the state is part of the battle snapshot and is
//! rolled back with everything else.

/// Deterministic random source with the exact sequence of `XG::Eva::EmRandom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct EmRandom {
    seed: u32,
}

impl EmRandom {
    pub const fn new(seed: u32) -> Self {
        Self { seed }
    }

    pub fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }

    pub fn seed(&self) -> u32 {
        self.seed
    }

    /// `EmRandom::GetInt`.
    pub fn next_u32(&mut self) -> u32 {
        self.seed = self
            .seed
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223)
            .rotate_left(16);
        self.seed
    }

    /// `EmRandom::GetFlt`: a float in `[0, 1)` built from the top 23 bits.
    pub fn next_f32(&mut self) -> f32 {
        let bits = (self.next_u32() >> 9) | 0x3f80_0000;
        f32::from_bits(bits) - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_emrandom_sequence() {
        // seed 0: 0 * a + c = 0x3c6ef35f, rotl 16 = 0xf35f3c6e.
        let mut r = EmRandom::new(0);
        assert_eq!(r.next_u32(), 0xf35f_3c6e);
        let mut r = EmRandom::new(0);
        let f = r.next_f32();
        assert_eq!(f, f32::from_bits((0xf35f_3c6eu32 >> 9) | 0x3f80_0000) - 1.0);
        assert!((0.0..1.0).contains(&f));
    }
}
