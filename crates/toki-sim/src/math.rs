//! Deterministic scalar math for the battle simulation.
//!
//! IEEE 754 already guarantees bit-identical results on every target for
//! `+ - * /`, `sqrt`, `abs`, `floor`, `ceil`, `round`, `trunc`, `min`, `max`
//! and comparisons, so the sim may use those `f32` methods directly. Rust
//! never contracts `a * b + c` into a fused multiply-add on its own.
//!
//! Transcendental functions are different: `f32::sin` and friends call the
//! platform's libm (glibc, the MSVC CRT, or the browser's `Math` routines on
//! wasm), and those differ in the last bits. Inside `toki-sim` always use the
//! functions here, which go through the pure-Rust `libm` crate and so produce
//! the same bits everywhere. `crates/toki-sim/clippy.toml` bans the `std`
//! versions.

use glam::{Quat, Vec3};

#[inline]
pub fn sin(x: f32) -> f32 {
    libm::sinf(x)
}

#[inline]
pub fn cos(x: f32) -> f32 {
    libm::cosf(x)
}

#[inline]
pub fn sin_cos(x: f32) -> (f32, f32) {
    libm::sincosf(x)
}

#[inline]
pub fn tan(x: f32) -> f32 {
    libm::tanf(x)
}

#[inline]
pub fn asin(x: f32) -> f32 {
    libm::asinf(x)
}

#[inline]
pub fn acos(x: f32) -> f32 {
    libm::acosf(x)
}

#[inline]
pub fn atan(x: f32) -> f32 {
    libm::atanf(x)
}

#[inline]
pub fn atan2(y: f32, x: f32) -> f32 {
    libm::atan2f(y, x)
}

#[inline]
pub fn exp(x: f32) -> f32 {
    libm::expf(x)
}

#[inline]
pub fn exp2(x: f32) -> f32 {
    libm::exp2f(x)
}

#[inline]
pub fn ln(x: f32) -> f32 {
    libm::logf(x)
}

#[inline]
pub fn log2(x: f32) -> f32 {
    libm::log2f(x)
}

#[inline]
pub fn log10(x: f32) -> f32 {
    libm::log10f(x)
}

#[inline]
pub fn powf(x: f32, y: f32) -> f32 {
    libm::powf(x, y)
}

/// Integer power by repeated squaring. `f32::powi` is an LLVM intrinsic whose
/// lowering (multiply chain or a runtime call) differs by target.
#[inline]
pub fn powi(mut base: f32, exp: i32) -> f32 {
    let mut n = exp.unsigned_abs();
    let mut acc = 1.0f32;
    while n > 0 {
        if n & 1 == 1 {
            acc *= base;
        }
        base *= base;
        n >>= 1;
    }
    if exp < 0 { 1.0 / acc } else { acc }
}

/// The turn by `angle` about the unit vector `axis`.
#[inline]
pub fn axis_angle(axis: Vec3, angle: f32) -> Quat {
    let (s, c) = sin_cos(angle * 0.5);
    Quat::from_xyzw(axis.x * s, axis.y * s, axis.z * s, c)
}

#[inline]
pub fn hypot(x: f32, y: f32) -> f32 {
    libm::hypotf(x, y)
}

#[inline]
pub fn cbrt(x: f32) -> f32 {
    libm::cbrtf(x)
}

/// Converts a 16-bit binary angle (`0x10000` = one full turn) to radians.
/// Angles cross the network in this form so that every peer starts from the
/// same bits.
#[inline]
pub fn bam16_to_radians(angle: u16) -> f32 {
    angle as f32 * (core::f32::consts::TAU / 65536.0)
}

/// Converts radians to a 16-bit binary angle, wrapping to one turn.
#[inline]
pub fn radians_to_bam16(radians: f32) -> u16 {
    let turns = radians / core::f32::consts::TAU;
    let frac = turns - turns.floor();
    ((frac * 65536.0).round() as u32 & 0xffff) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powi_matches_repeated_multiplication() {
        assert_eq!(powi(1.5, 3), 1.5 * 1.5 * 1.5);
        assert_eq!(powi(2.0, -2), 0.25);
        assert_eq!(powi(7.0, 0), 1.0);
    }

    #[test]
    fn binary_angle_round_trips() {
        for a in [0u16, 1, 0x4000, 0x8000, 0xc000, 0xffff] {
            assert_eq!(radians_to_bam16(bam16_to_radians(a)), a);
        }
    }

    /// Bit patterns from the pure-Rust libm. If one of these changes, a libm
    /// upgrade changed results and old replays and peers on the old build
    /// would desync.
    #[test]
    fn libm_bits_are_pinned() {
        assert_eq!(sin(1.0).to_bits(), 0x3f57_6aa4);
        assert_eq!(cos(1.0).to_bits(), 0x3f0a_5140);
        assert_eq!(atan2(1.0, 2.0).to_bits(), 0x3eed_6338);
    }
}
