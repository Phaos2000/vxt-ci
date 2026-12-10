//! Round-to-zero arithmetic for FPSCR.RM = 01.
//!
//! Each function takes the round-to-nearest result `r` that the host computes and moves it one
//! step toward zero when the exact result lies between `r` and zero. Whether it does is decided
//! by the sign of `t`, a value with the sign of `exact - r`, found with error-free transformations
//! (TwoSum, an exact f64 product, or a fused multiply-add residual). Only the sign of `t` matters,
//! and rounding never changes a sign, so any correct way of computing `t` gives the same result:
//! the JIT's inline code uses the same rule. A finite exact result that rounds to infinity becomes
//! the largest finite value, as truncation requires. NaN and infinite operands pass through.

#![allow(clippy::cast_possible_truncation, reason = "f64 to f32 conversions are the rounding step")]

use crate::cpu::fpscr;

/// FPSCR selects round-to-zero (RM = 01). RM = 10 and 11 are reserved and round to nearest.
#[must_use]
pub const fn to_zero(fpscr: u32) -> bool {
    fpscr & fpscr::RM == 1
}

/// `r`, or `a` quieted when `a` is a NaN. x86 returns the first operand's NaN when both operands
/// of an add or multiply are NaNs, but the compiler may swap the operands of those (they
/// commute); this pins the choice to `a`, as the JIT's code does.
#[must_use]
pub fn nan_first64(a: f64, r: f64) -> f64 {
    if a.is_nan() { f64::from_bits(a.to_bits() | 0x0008_0000_0000_0000) } else { r }
}

/// Single-precision [`nan_first64`].
#[must_use]
pub fn nan_first32(a: f32, r: f32) -> f32 {
    if a.is_nan() { f32::from_bits(a.to_bits() | 0x0040_0000) } else { r }
}

/// The FMAC value `a * b + c` in f64 before rounding to single: the product is exact, NaNs are
/// taken first from `a`, then from the product.
#[must_use]
pub fn fmac_f64(a: f32, b: f32, c: f32) -> f64 {
    let (x, y, z) = (f64::from(a), f64::from(b), f64::from(c));
    let p = nan_first64(x, x * y);
    nan_first64(p, p + z)
}

/// `(s, e)` with `s = a + b` rounded and `s + e == a + b` exactly (Knuth's TwoSum).
#[must_use]
pub fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = nan_first64(a, a + b);
    let bb = s - a;
    let e = (a - (s - bb)) + (b - bb);
    (s, e)
}

/// `r` one step toward zero if `t` (the sign of `exact - r`) points toward zero.
#[must_use]
pub fn toward_zero32(r: f32, t: f64) -> f32 {
    let away = if r > 0.0 { t < 0.0 } else { r < 0.0 && t > 0.0 };
    if away { f32::from_bits(r.to_bits() - 1) } else { r }
}

/// Double-precision [`toward_zero32`].
#[must_use]
pub fn toward_zero64(r: f64, t: f64) -> f64 {
    let away = if r > 0.0 { t < 0.0 } else { r < 0.0 && t > 0.0 };
    if away { f64::from_bits(r.to_bits() - 1) } else { r }
}

/// `t` for a single result `r` of an exact value `hi + lo` (`|lo|` at most half an f64 ulp of `hi`).
#[must_use]
pub fn residual32(r: f32, hi: f64, lo: f64) -> f64 {
    (hi - f64::from(r)) + lo
}

/// Single `a + b`, truncated.
#[must_use]
pub fn add32(a: f32, b: f32) -> f32 {
    let r = a + b;
    let (s, e) = two_sum(f64::from(a), f64::from(b));
    toward_zero32(r, residual32(r, s, e))
}

/// Single `a - b`, truncated.
#[must_use]
pub fn sub32(a: f32, b: f32) -> f32 {
    let r = a - b;
    let (s, e) = two_sum(f64::from(a), -f64::from(b));
    toward_zero32(r, residual32(r, s, e))
}

/// Single `a * b`, truncated (the f64 product is exact).
#[must_use]
pub fn mul32(a: f32, b: f32) -> f32 {
    let r = a * b;
    toward_zero32(r, residual32(r, f64::from(a) * f64::from(b), 0.0))
}

/// Single `a / b`, truncated: `exact - r` has the sign of `(a - r*b) * b`, and `r*b` is exact in f64.
#[must_use]
pub fn div32(a: f32, b: f32) -> f32 {
    let r = a / b;
    let (x, y) = (f64::from(a), f64::from(b));
    toward_zero32(r, (x - f64::from(r) * y) * y.signum())
}

/// Single square root, truncated: `exact - r` has the sign of `a - r*r`.
#[must_use]
pub fn sqrt32(a: f32) -> f32 {
    let r = a.sqrt();
    let rr = f64::from(r);
    toward_zero32(r, f64::from(a) - rr * rr)
}

/// FMAC `a * b + c` as the interpreter computes it (f64 product and sum, then f32), truncated
/// against the exact value.
#[must_use]
pub fn fmac32(a: f32, b: f32, c: f32) -> f32 {
    let (x, y) = (f64::from(a), f64::from(b));
    let (s, e) = two_sum(nan_first64(x, x * y), f64::from(c));
    let r = s as f32;
    toward_zero32(r, residual32(r, s, e))
}

/// An f64 value (exact or as accurate as the caller has it) to single, truncated.
#[must_use]
pub fn cvt32(x: f64) -> f32 {
    let r = x as f32;
    toward_zero32(r, residual32(r, x, 0.0))
}

/// Double `a + b`, truncated.
#[must_use]
pub fn add64(a: f64, b: f64) -> f64 {
    let (r, e) = two_sum(a, b);
    toward_zero64(r, overflow(r, a, b).unwrap_or(e))
}

/// Double `a - b`, truncated.
#[must_use]
pub fn sub64(a: f64, b: f64) -> f64 {
    let (r, e) = two_sum(a, -b);
    toward_zero64(r, overflow(r, a, b).unwrap_or(e))
}

/// Double `a * b`, truncated: the fused residual `a*b - r` is exact.
#[must_use]
pub fn mul64(a: f64, b: f64) -> f64 {
    let r = a * b;
    toward_zero64(r, a.mul_add(b, -r))
}

/// Double `a / b`, truncated: `exact - r` has the sign of `(a - r*b) * b`.
#[must_use]
pub fn div64(a: f64, b: f64) -> f64 {
    let r = a / b;
    toward_zero64(r, (-r).mul_add(b, a) * b.signum())
}

/// Double square root, truncated: `exact - r` has the sign of `a - r*r`.
#[must_use]
pub fn sqrt64(a: f64) -> f64 {
    let r = a.sqrt();
    toward_zero64(r, (-r).mul_add(r, a))
}

/// For a sum that overflowed from finite operands, a `t` pointing toward zero (TwoSum gives NaN).
fn overflow(r: f64, a: f64, b: f64) -> Option<f64> {
    (r.is_infinite() && a.is_finite() && b.is_finite()).then_some(-r)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact truncation of a rational given as f64 numerator over a positive power of two is hard
    /// to state in general, so these check known cases and the one-ulp bound against nearest.
    #[test]
    fn known_cases() {
        // 1 + 2^-24 is a tie: nearest gives 1 (even), zero gives 1.
        assert_eq!(add32(1.0, f32::EPSILON / 2.0), 1.0);
        // 1 - 2^-30: nearest gives 1, zero gives the largest float below 1.
        assert_eq!(sub32(1.0, 2f32.powi(-30)), f32::from_bits(1.0f32.to_bits() - 1));
        assert_eq!(add32(-1.0, -(2f32.powi(-30))), -1.0);
        assert_eq!(add32(-1.0, 2f32.powi(-30)), -f32::from_bits(1.0f32.to_bits() - 1));
        // 2/3 = 0x3F2AAAAB under nearest, which is above the exact value.
        assert_eq!(div32(2.0, 3.0), f32::from_bits((2.0f32 / 3.0).to_bits() - 1));
        assert_eq!(div32(-2.0, 3.0), -f32::from_bits((2.0f32 / 3.0).to_bits() - 1));
        assert_eq!(div32(2.0, -3.0), -f32::from_bits((2.0f32 / 3.0).to_bits() - 1));
        // sqrt(2): nearest 1.41421354 is below the exact 1.41421356, so it stays.
        assert_eq!(sqrt32(2.0), 2f32.sqrt());
        // Overflow truncates to the largest finite value; infinities and NaN pass.
        assert_eq!(mul32(f32::MAX, 2.0), f32::MAX);
        assert_eq!(mul32(-f32::MAX, 2.0), -f32::MAX);
        assert_eq!(add32(f32::INFINITY, 1.0), f32::INFINITY);
        assert_eq!(div32(1.0, 0.0), f32::INFINITY);
        assert!(add32(f32::NAN, 1.0).is_nan());
        assert_eq!(add64(f64::MAX, f64::MAX), f64::MAX);
        assert_eq!(div64(1.0, 0.0), f64::INFINITY);
        // 16777217 does not fit in f32: nearest gives 16777216 (even), zero too; 16777219 rounds up.
        assert_eq!(cvt32(16_777_217.0), 16_777_216.0);
        assert_eq!(cvt32(16_777_219.0), 16_777_218.0);
        assert_eq!(cvt32(-16_777_219.0), -16_777_218.0);
        // Double: 1 - 2^-60 truncates below 1; nearest 0.1 * 3 and sqrt(2) are above the exact values.
        assert_eq!(sub64(1.0, 2f64.powi(-60)), f64::from_bits(1.0f64.to_bits() - 1));
        assert_eq!(mul64(0.1, 3.0), f64::from_bits((0.1f64 * 3.0).to_bits() - 1));
        assert_eq!(sqrt64(2.0), f64::from_bits(2f64.sqrt().to_bits() - 1));
        // FMAC: 1 * 1 + 2^-30.
        assert_eq!(fmac32(1.0, 1.0, 2f32.powi(-30)), 1.0);
        assert_eq!(fmac32(1.0, 1.0, -(2f32.powi(-30))), f32::from_bits(1.0f32.to_bits() - 1));
    }

    /// Against an independent truncation: the f64 sum of two f32 values with nearby exponents is
    /// exact, so truncating it to f32 by bit masking is the reference.
    #[test]
    fn add_matches_reference() {
        let mut s = 0x1234_5678u32;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        for _ in 0..200_000 {
            let a = f32::from_bits((next() & 0x83FF_FFFF) | 0x3C00_0000);
            let b = f32::from_bits((next() & 0x83FF_FFFF) | 0x3C00_0000);
            for (got, exact) in [(add32(a, b), f64::from(a) + f64::from(b)), (mul32(a, b), f64::from(a) * f64::from(b))] {
                let near = exact as f32;
                let want = if f64::from(near).abs() > exact.abs() { f32::from_bits(near.to_bits() - 1) } else { near };
                assert_eq!(got.to_bits(), want.to_bits(), "{a} {b} {exact}");
            }
            // Division and square root: the result is not above the exact value in magnitude,
            // and the next value away from zero is (checked with exact f64 products).
            let q = div32(a, b);
            let up = f32::from_bits(q.to_bits() + 1);
            let (x, y) = (f64::from(a).abs(), f64::from(b).abs());
            assert!(f64::from(q).abs() * y <= x && f64::from(up).abs() * y > x, "{a} / {b}");
            let r = sqrt32(a.abs());
            let rup = f32::from_bits(r.to_bits() + 1);
            assert!(f64::from(r) * f64::from(r) <= x && f64::from(rup) * f64::from(rup) > x, "sqrt {a}");
        }
    }
}
