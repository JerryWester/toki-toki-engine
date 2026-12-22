//! Order-sensitive state checksums for desync detection.
//!
//! Peers exchange a checksum of confirmed frames, and the sync test compares
//! checksums of the same frame simulated twice. Floats are hashed by their
//! bits, so any rounding difference shows up as a mismatch.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;

/// FNV-1a over 64 bits. Not cryptographic; it only has to be cheap and
/// identical on every platform (no per-process seed, unlike `std`'s hasher).
#[derive(Debug, Clone)]
pub struct StateHasher(u64);

impl Default for StateHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl StateHasher {
    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// State that contributes to the battle checksum. Implement it for every type
/// that lives in the rolled-back state, covering every field: a field left out
/// here is a field whose desyncs go unnoticed.
pub trait Checksum {
    fn checksum(&self, h: &mut StateHasher);
}

macro_rules! int_checksum {
    ($($t:ty),*) => {$(
        impl Checksum for $t {
            fn checksum(&self, h: &mut StateHasher) {
                h.write(&self.to_le_bytes());
            }
        }
    )*};
}
int_checksum!(u8, u16, u32, u64, i8, i16, i32, i64);

impl Checksum for usize {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u64).checksum(h);
    }
}

impl Checksum for bool {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for f32 {
    fn checksum(&self, h: &mut StateHasher) {
        self.to_bits().checksum(h);
    }
}

impl Checksum for Vec3 {
    fn checksum(&self, h: &mut StateHasher) {
        self.x.checksum(h);
        self.y.checksum(h);
        self.z.checksum(h);
    }
}

impl Checksum for str {
    fn checksum(&self, h: &mut StateHasher) {
        self.len().checksum(h);
        h.write(self.as_bytes());
    }
}

impl<T: Checksum> Checksum for Option<T> {
    fn checksum(&self, h: &mut StateHasher) {
        match self {
            None => 0u8.checksum(h),
            Some(v) => {
                1u8.checksum(h);
                v.checksum(h);
            }
        }
    }
}

impl<T: Checksum> Checksum for [T] {
    fn checksum(&self, h: &mut StateHasher) {
        self.len().checksum(h);
        for v in self {
            v.checksum(h);
        }
    }
}

impl<T: Checksum> Checksum for Vec<T> {
    fn checksum(&self, h: &mut StateHasher) {
        self.as_slice().checksum(h);
    }
}

impl<T: Checksum> Checksum for BTreeSet<T> {
    fn checksum(&self, h: &mut StateHasher) {
        self.len().checksum(h);
        for v in self {
            v.checksum(h);
        }
    }
}

impl<K: Checksum, V: Checksum> Checksum for BTreeMap<K, V> {
    fn checksum(&self, h: &mut StateHasher) {
        self.len().checksum(h);
        for (k, v) in self {
            k.checksum(h);
            v.checksum(h);
        }
    }
}

impl Checksum for crate::rng::EmRandom {
    fn checksum(&self, h: &mut StateHasher) {
        self.seed().checksum(h);
    }
}

/// Convenience: checksum of one value.
pub fn checksum_of<T: Checksum + ?Sized>(v: &T) -> u64 {
    let mut h = StateHasher::default();
    v.checksum(&mut h);
    h.finish()
}
