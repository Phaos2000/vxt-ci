//! Bit-exact FIPR (inner product) and FTRV (matrix times vector) of the SH7750's vector unit.
//!
//! The hardware does not compute these as IEEE sums of IEEE products. Each product comes from a
//! 24 x 24 truncated Booth radix-4 multiplier that keeps 28 bits (partial-product rows cut below
//! column 16, a negative row is a one's complement whose "hot one" only survives from column 18
//! up, rows 0-2 add a majority carry from column 15, rows 6-8 lose the parity of their column-16
//! bits, then 2^19 is added and the low 20 bits dropped). The four 28-bit products are aligned to
//! the largest exponent by plain truncation (no guard bits), added exactly, and the sum is rounded
//! once, to nearest-even or toward zero by FPSCR.RM. FTRV is four such inner products.
//!
//! This is a Rust port of the FIPR/FTRV part of `sh4_fpu_approx.h` by Stefanos Kornilios Mitsis
//! Poiitidis (2026), which was verified against a real SH-4 (Dreamcast) with no mismatches on
//! 32 M + 5.2 M FIPR vectors (DN = 1), 1 M denormal vectors (DN = 0) and 524,288 FTRV matrices, in
//! both rounding modes. Write-up: <https://drk.emudev.org/blog/sh4-fpu/>. The original is under the
//! MIT licence:
//!
//! > The MIT License (MIT)
//! >
//! > Copyright © 2026 Stefanos Kornilios Mitsis Poiitidis
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//! > and associated documentation files (the "Software"), to deal in the Software without
//! > restriction, including without limitation the rights to use, copy, modify, merge, publish,
//! > distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
//! > Software is furnished to do so, subject to the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all copies or
//! > substantial portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
//! > BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//! > NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! > DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! > OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//!
//! Only the result values are modelled (the cause/flag bits and FPU-exception traps are not: the
//! interpreter does not model FPU exceptions for any instruction).

#![allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::many_single_char_names,
    reason = "a port of bit-level hardware arithmetic, kept close to the measured model"
)]

/// The truncated Booth radix-4 multiplier array, before the rounding constant 2^19 that every
/// product register adds. `rec` is the recoded operand, `mul` the multiplicand (both 24-bit
/// mantissas with the hidden bit). Rows 9 and up are exact and taken as one ordinary product.
fn booth_array(rec: i64, mul: i64) -> i64 {
    let lo = (rec as u32) & 0x3_ffff; // bits 17..0 feed digits 0..8
    let slo = i64::from(lo) - if lo & 0x2_0000 != 0 { 0x4_0000 } else { 0 };
    let mut total = (rec - slo) * mul; // digits 9..13: exact
    let mut bits = lo << 1; // bit -1 = 0
    let (mut majority15, mut parity16) = (0, 0);
    for k in 0..9 {
        let d = (bits & 1) as i64 + ((bits >> 1) & 1) as i64 - 2 * ((bits >> 2) & 1) as i64;
        let mag = d.abs() * mul;
        let row = (if d < 0 { !mag } else { mag }) * (1i64 << (2 * k));
        // `>>` on i64 is arithmetic in Rust.
        total += (row >> 16) * 65_536;
        if k < 3 {
            majority15 += (row >> 15) & 1;
        }
        if k >= 6 {
            parity16 ^= (row >> 16) & 1;
        }
        bits >>= 2;
    }
    if majority15 >= 2 {
        total += 65_536;
    }
    if parity16 != 0 {
        total -= 65_536;
    }
    total
}

/// One inner product of `mul[i]` (the multiplicand operands) and `rec[i]` (the Booth-recoded
/// ones), as IEEE single bit patterns. `round_to_zero` is FPSCR.RM = 01, `dn` is FPSCR.DN.
#[must_use]
pub fn dot(mul: [u32; 4], rec: [u32; 4], round_to_zero: bool, dn: bool) -> u32 {
    let (mut nan, mut pinf, mut ninf) = (false, 0, 0);
    let sign0 = ((mul[0] ^ rec[0]) >> 31) & 1;
    let mut prods: [(bool, i32, i64); 4] = [(false, 0, 0); 4];
    let mut n = 0;
    for i in 0..4 {
        let (a, b) = (mul[i], rec[i]);
        let (mut fa, mut fb) = (a & 0x7f_ffff, b & 0x7f_ffff);
        let (mut ea, mut eb) = (((a >> 23) & 0xff) as i32, ((b >> 23) & 0xff) as i32);
        let neg = (a ^ b) >> 31 != 0;
        let za = ea == 0 && (dn || fa == 0);
        let zb = eb == 0 && (dn || fb == 0);
        let (ia, ib) = (ea == 255 && fa == 0, eb == 255 && fb == 0);
        let (na, nb) = (ea == 255 && fa != 0, eb == 255 && fb != 0);
        if na || nb || (ia && zb) || (ib && za) {
            nan = true;
            continue;
        }
        if ia || ib {
            if neg {
                ninf += 1;
            } else {
                pinf += 1;
            }
            continue;
        }
        if za || zb {
            continue;
        }
        // A DN = 0 denormal enters with no hidden bit and exponent 1.
        if ea == 0 {
            ea = 1;
        } else {
            fa |= 0x80_0000;
        }
        if eb == 0 {
            eb = 1;
        } else {
            fb |= 0x80_0000;
        }
        if ea + eb <= 75 {
            continue;
        }
        let p = (booth_array(i64::from(fb), i64::from(fa)) + (1 << 19)) >> 20; // the 28-bit product register
        if p == 0 {
            continue;
        }
        prods[n] = (neg, ea + eb, p);
        n += 1;
    }
    if nan || (pinf > 0 && ninf > 0) {
        return 0x7fbf_ffff;
    }
    if pinf + ninf >= 2 {
        // Two or more infinities of one sign take the sign of product 0 (a measured quirk).
        return if sign0 != 0 { 0xff80_0000 } else { 0x7f80_0000 };
    }
    if pinf > 0 {
        return 0x7f80_0000;
    }
    if ninf > 0 {
        return 0xff80_0000;
    }
    let prods = &prods[..n];
    let emax = prods.iter().map(|p| p.1).max().unwrap_or(0);
    let mut sum: i64 = 0;
    for &(neg, e, p) in prods {
        let d = emax - e;
        let x = if d >= 40 { 0 } else { p >> d };
        sum += if neg { -x } else { x };
    }
    if sum == 0 {
        return 0; // an exact zero sum is +0
    }
    let sign = u32::from(sum < 0);
    let s = sum.abs();
    let top = 63 - s.leading_zeros() as i32;
    let mut e = top + emax - 280 + 127; // biased exponent before rounding
    let mut sh = top - 23;
    let denormal = e < 1 && !dn;
    if denormal {
        sh += 1 - e; // DN = 0: round once at the denormal position
    }
    let mut q = if sh >= 62 {
        0
    } else if sh > 0 {
        let r = s & ((1i64 << sh) - 1);
        let h = 1i64 << (sh - 1);
        let q = s >> sh;
        if !round_to_zero && (r > h || (r == h && q & 1 != 0)) { q + 1 } else { q }
    } else {
        s << -sh
    };
    if denormal {
        // A carry into 2^23 is the smallest normal.
        return (sign << 31) | q as u32;
    }
    if q >> 24 != 0 {
        q >>= 1;
        e += 1;
    }
    if e < 1 {
        return sign << 31; // DN = 1: underflow to a signed zero
    }
    if e >= 255 {
        return (sign << 31) | if round_to_zero { 0x7f7f_ffff } else { 0x7f80_0000 };
    }
    (sign << 31) | ((e as u32) << 23) | (q as u32 & 0x7f_ffff)
}

/// `FIPR FVm, FVn`: the value written to `FR[n + 3]`.
#[must_use]
pub fn fipr(fvm: [u32; 4], fvn: [u32; 4], round_to_zero: bool, dn: bool) -> u32 {
    dot(fvm, fvn, round_to_zero, dn)
}

/// `FTRV XMTRX, FVn`: `xmtrx[i + 4 * j]` is row `i`, column `j` (XF0..XF15); returns the new `FVn`.
#[must_use]
pub fn ftrv(xmtrx: &[u32; 16], fv: [u32; 4], round_to_zero: bool, dn: bool) -> [u32; 4] {
    std::array::from_fn(|i| dot(fv, std::array::from_fn(|j| xmtrx[i + 4 * j]), round_to_zero, dn))
}

#[cfg(test)]
#[allow(clippy::float_cmp, clippy::needless_range_loop, clippy::cast_precision_loss, reason = "exact test values")]
mod tests {
    use super::*;

    fn bits(v: [f32; 4]) -> [u32; 4] {
        v.map(f32::to_bits)
    }

    fn fipr_f(a: [f32; 4], b: [f32; 4], rz: bool) -> f32 {
        f32::from_bits(fipr(bits(a), bits(b), rz, true))
    }

    #[test]
    fn short_mantissas_are_exact() {
        // Products with few mantissa bits lose nothing in the truncated array.
        assert_eq!(fipr_f([1.0, 2.0, 3.0, 4.0], [1.0, 1.0, 1.0, 1.0], false), 10.0);
        assert_eq!(fipr_f([1.5, -2.0, 0.25, 8.0], [2.0, 3.0, 4.0, 0.5], true), 3.0 - 6.0 + 1.0 + 4.0);
        assert_eq!(fipr_f([0.0; 4], [1.0; 4], false).to_bits(), 0, "exact zero is +0");
        assert_eq!(fipr_f([1.0, -1.0, 0.0, 0.0], [1.0, 1.0, 0.0, 0.0], false).to_bits(), 0, "cancellation gives +0");
    }

    #[test]
    fn special_operands() {
        let inf = f32::INFINITY;
        assert_eq!(fipr(bits([f32::NAN, 1.0, 1.0, 1.0]), bits([1.0; 4]), false, true), 0x7fbf_ffff);
        assert_eq!(fipr(bits([inf, 0.0, 0.0, 0.0]), bits([0.0, 1.0, 1.0, 1.0]), false, true), 0x7fbf_ffff, "inf * 0");
        assert_eq!(fipr(bits([inf, -inf, 0.0, 0.0]), bits([1.0, 1.0, 0.0, 0.0]), false, true), 0x7fbf_ffff);
        assert_eq!(fipr(bits([-inf, 1.0, 0.0, 0.0]), bits([1.0, 1.0, 0.0, 0.0]), false, true), 0xff80_0000);
        // Two infinities of one sign take product 0's sign, even when product 0 is finite.
        assert_eq!(fipr(bits([-1.0, -inf, -inf, 0.0]), bits([1.0, 1.0, 1.0, 0.0]), false, true), 0xff80_0000);
        assert_eq!(fipr(bits([1.0, -inf, -inf, 0.0]), bits([1.0, 1.0, 1.0, 0.0]), false, true), 0x7f80_0000);
        // Overflow: infinity to nearest, the largest finite value toward zero.
        let big = [f32::MAX, f32::MAX, 0.0, 0.0];
        assert_eq!(fipr(bits(big), bits([2.0, 2.0, 0.0, 0.0]), false, true), 0x7f80_0000);
        assert_eq!(fipr(bits(big), bits([2.0, 2.0, 0.0, 0.0]), true, true), 0x7f7f_ffff);
    }

    #[test]
    fn denormals_follow_dn() {
        let tiny = f32::from_bits(0x0000_0400); // a denormal operand
        // DN = 1: a denormal operand is zero.
        assert_eq!(fipr(bits([tiny, 0.0, 0.0, 0.0]), bits([2.0, 0.0, 0.0, 0.0]), false, true), 0);
        // DN = 0: it enters as it is and the result is the denormal 2 * tiny.
        assert_eq!(fipr(bits([tiny, 0.0, 0.0, 0.0]), bits([2.0, 0.0, 0.0, 0.0]), false, false), 0x0000_0800);
        // A normal product that falls below the normal range: signed zero with DN = 1.
        let small = f32::from_bits(0x0080_0000); // 2^-126
        assert_eq!(fipr(bits([-small, 0.0, 0.0, 0.0]), bits([0.5, 0.0, 0.0, 0.0]), false, true), 0x8000_0000);
        assert_eq!(fipr(bits([-small, 0.0, 0.0, 0.0]), bits([0.5, 0.0, 0.0, 0.0]), false, false), 0x8040_0000);
    }

    /// A deterministic pseudo-random generator for the sweep below.
    fn xorshift(s: &mut u64) -> u32 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        *s as u32
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, reason = "test arithmetic")]
    fn random_sums_stay_within_two_ulps_of_the_exact_value() {
        // The hardware error bound: 28-bit products and truncating alignment lose at most a couple
        // of units in the last place against the exactly rounded sum when there is no heavy
        // cancellation. (Even with RZ the result can lie above the exact sum: each product register
        // adds 2^19 before dropping 20 bits.)
        let mut s = 0x1234_5678_9abc_def0u64;
        let mut differs = 0;
        for _ in 0..200_000 {
            let v: [f32; 8] = std::array::from_fn(|_| {
                let m = xorshift(&mut s) & 0x807f_ffff;
                f32::from_bits(m | ((120 + xorshift(&mut s) % 16) << 23))
            });
            let (a, b) = ([v[0], v[1], v[2], v[3]], [v[4], v[5], v[6], v[7]]);
            // Same-sign products: no cancellation.
            let (a, b) = (a.map(f32::abs), b.map(f32::abs));
            let exact: f64 = (0..4).map(|i| f64::from(a[i]) * f64::from(b[i])).sum();
            for rz in [false, true] {
                let hw = fipr_f(a, b, rz);
                let ieee = if rz { crate::round::cvt32(exact) } else { exact as f32 };
                let ulps = (i64::from(hw.to_bits()) - i64::from(ieee.to_bits())).abs();
                assert!(ulps <= 2, "{a:?} . {b:?}: hardware {hw:e}, exact {exact:e}, {ulps} ulps");
                differs += usize::from(ulps != 0);
            }
        }
        // The truncated products really do change results (this is why the model exists).
        assert!(differs > 1000, "only {differs} of 400000 results differ from IEEE");
    }

    #[test]
    fn ftrv_is_four_inner_products_over_the_rows() {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = (i as f32 + 1.0).to_bits();
        }
        let v = bits([1.0, 2.0, 3.0, 4.0]);
        let out = ftrv(&m, v, false, true);
        for (i, o) in out.iter().enumerate() {
            let row: [u32; 4] = std::array::from_fn(|j| m[i + 4 * j]);
            assert_eq!(*o, dot(v, row, false, true));
            let want: f32 = (0..4).map(|j| (i + 4 * j + 1) as f32 * (j + 1) as f32).sum();
            assert_eq!(f32::from_bits(*o), want);
        }
    }
}
