//! The host FPU's rounding mode during a run (hardware round-to-zero).
//!
//! The SH-4 OS runs its sound code with FPSCR.RM = 01 (round toward zero). Without help the inline
//! code computes each single-precision result rounded to nearest and corrects it toward zero with
//! an error-free transformation (`inline::toward_zero_f32`): about twenty host instructions for one
//! FADD, FSUB, FMUL, FMAC or FLOAT. The host FPU can round toward zero itself (x86-64: MXCSR.RC =
//! 11; `AArch64`: `FPCR.RMode` = 11), and then every one of those is the plain host instruction:
//!
//! * FADD, FSUB, FMUL: IEEE single operations rounded toward zero, which is what the SH-4 does.
//! * FMAC: the exact f64 product (a 24x24-bit product fits in 53 bits), an f64 add rounded toward
//!   zero, then a demotion to f32 rounded toward zero. Truncating twice is truncating once: every
//!   f32 is an f64, so no f32 lies between the exact sum and its f64 truncation.
//! * FLOAT: the exact f64 of the int32, demoted toward zero.
//! * A finite result too large for f32 becomes the largest finite value, as truncation requires;
//!   NaN and infinity behave as before (the host instruction is the same, only RC differs).
//!
//! Only blocks whose key has RM = 01 are compiled for it ([`crate::inline::Mode::hw_rz`]), and a
//! run never chains past an FPSCR write ([`crate::codegen`]'s `may_chain_after`), so every block of
//! a run has the RM of the CPU when the run starts. [`execute`](crate::runtime::execute) switches
//! the host to round-to-zero for the run when that RM is 01, and the step helper switches back to
//! the caller's mode around each interpreted step, because Rust code (the interpreter's
//! `sh4::round`) assumes round to nearest. No Rust floating-point code runs while the mode is
//! changed.
//!
//! Cranelift folds `fadd`, `fsub` and `fmul` of two constants at compile time, rounding to
//! nearest. The only FP constants the guest can feed them are FLDI0 and FLDI1, so blocks that round
//! in hardware load those from memory instead (`inline::fldi_const`): no arithmetic on them can be
//! folded.
//!
//! `SH4_JIT_HWRZ=0` turns this off (the software correction is used).
//!
//! FPSCR.DN = 1, which the sound code also runs with, is done the same way: the host flushes
//! denormal operands and results itself ([`with_dn`]), so the inline code needs no compare and
//! select per operand and result. `SH4_JIT_HWDN=0` turns that part off.

use std::sync::OnceLock;

/// Whether the hardware round-to-zero path is used in this process.
#[must_use]
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| supported() && std::env::var("SH4_JIT_HWRZ").map_or(true, |v| v != "0"))
}

/// Whether this target has a way to set the rounding mode.
#[must_use]
pub const fn supported() -> bool {
    cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
}

/// The control word with round-toward-zero selected (and nothing else changed).
#[must_use]
pub const fn with_rz(word: u32) -> u32 {
    word | RZ_BITS
}

/// Whether the hardware denormal flush is used as well (`SH4_JIT_HWDN=0` turns it off). It is used
/// only together with hardware round-to-zero: see [`with_dn`].
#[must_use]
pub fn dn_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| enabled() && std::env::var("SH4_JIT_HWDN").map_or(true, |v| v != "0"))
}

/// The control word with the denormal flush selected as well: denormal operands read as zero and
/// tiny results become zero, both keeping their sign (x86-64: MXCSR.DAZ, bit 6, and MXCSR.FTZ,
/// bit 15; `AArch64`: FPCR.FZ, bit 24, which does both). That is FPSCR.DN = 1 as the interpreter
/// models it (`flush32`: every arithmetic operand, and the result after rounding), given that:
///
/// * The host also rounds toward zero (FPSCR.RM = 01). x86-64 decides that a result is tiny after
///   rounding and `AArch64` before; the interpreter flushes a result that is denormal after
///   rounding. Under truncation all three agree: the exact value is below 2^-126 exactly when its
///   truncation is. Under round-to-nearest a value just below 2^-126 can round up to it, so the
///   flush is never used without round-to-zero.
/// * Every inline operation that reads an FR value as a number is one whose operands the
///   interpreter flushes (FADD, FSUB, FMUL, FMAC, FCMP, FTRC). Moves, FABS and FNEG are bit
///   operations, which neither host flushes. FMAC's f64 intermediate values are never denormal (a
///   product of two flushed f32 values is 0 or at least 2^-252 in magnitude).
/// * Helper steps (the interpreter, FDIV, FSQRT, FIPR, FTRV, double precision) run under the
///   caller's control word, as for round-to-zero.
#[must_use]
pub const fn with_dn(word: u32) -> u32 {
    word | DN_BITS
}

#[cfg(target_arch = "x86_64")]
const DN_BITS: u32 = 1 << 6 | 1 << 15;
#[cfg(target_arch = "aarch64")]
const DN_BITS: u32 = 1 << 24;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const DN_BITS: u32 = 0;

#[cfg(target_arch = "x86_64")]
const RZ_BITS: u32 = 0b11 << 13;
#[cfg(target_arch = "aarch64")]
const RZ_BITS: u32 = 0b11 << 22;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const RZ_BITS: u32 = 0;

/// The current control word (MXCSR or the low half of FPCR).
#[must_use]
#[inline]
pub fn get() -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        let mut w: u32 = 0;
        // SAFETY: STMXCSR writes four bytes to the pointer, which is a live local.
        unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut w, options(nostack, preserves_flags)) };
        w
    }
    #[cfg(target_arch = "aarch64")]
    {
        let w: u64;
        // SAFETY: reading FPCR has no side effect.
        unsafe { std::arch::asm!("mrs {}, fpcr", out(reg) w, options(nomem, nostack, preserves_flags)) };
        w as u32
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        0
    }
}

/// Set the control word (a value from [`get`], possibly through [`with_rz`]).
#[inline]
pub fn set(word: u32) {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: LDMXCSR reads four bytes from a live local. The value is a control word read
        // by STMXCSR with at most RC, DAZ and FTZ changed (every x86-64 CPU has DAZ), so no
        // reserved bit is set (which would fault). Changing the mode affects only floating-point code run before it is restored;
        // see the module documentation for which code that is.
        unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const word, options(nostack, readonly, preserves_flags)) };
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: as for x86-64: the word is FPCR as read, with at most RMode and FZ changed.
        unsafe { std::arch::asm!("msr fpcr, {}", in(reg) u64::from(word), options(nomem, nostack, preserves_flags)) };
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let _ = word;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mode really changes host rounding, and is restored.
    #[test]
    #[allow(clippy::float_cmp, reason = "exact results are the point")]
    fn host_rounds_toward_zero_and_restores() {
        if !supported() {
            return;
        }
        let a = std::hint::black_box(1.0f32);
        let b = std::hint::black_box(f32::EPSILON * 0.75);
        let saved = get();
        set(with_rz(saved));
        // black_box on the results keeps each operation between the two mode changes.
        let rz = std::hint::black_box(std::hint::black_box(a) + std::hint::black_box(b));
        let rz_neg = std::hint::black_box(std::hint::black_box(-a) - std::hint::black_box(b));
        set(saved);
        let rn = std::hint::black_box(a) + std::hint::black_box(b);
        // MXCSR bits 0-5 are sticky exception flags (the inexact add sets one); compare the controls.
        let flags = if cfg!(target_arch = "x86_64") { 0x3f } else { 0 };
        assert_eq!(get() & !flags, saved & !flags);
        assert_eq!(rz, 1.0);
        assert_eq!(rz_neg, -1.0);
        assert_eq!(rn, 1.0 + f32::EPSILON);
    }

    /// With the flush on, the host gives FPSCR.DN = 1 results: denormal operands read as signed
    /// zeros, exact and inexact tiny results become signed zeros, 2^-126 itself is kept.
    #[test]
    fn host_flushes_denormals_with_round_to_zero() {
        if !supported() {
            return;
        }
        let bb = std::hint::black_box::<f32>;
        let den = f32::from_bits(0x0040_0000); // 2^-127
        let saved = get();
        set(with_dn(with_rz(saved)));
        let r_den_in = bb(bb(-den) * bb(1.0)); // -0: the operand reads as -0
        let r_exact = bb(bb(2f32.powi(-100)) * bb(2f32.powi(-27))); // 2^-127 exactly: flushed to +0
        let r_inexact = bb(bb(-f32::MIN_POSITIVE) * bb(0.999)); // tiny and inexact: -0
        let r_min = bb(bb(f32::MIN_POSITIVE) * bb(1.0)); // 2^-126 is normal: kept
        let r_cmp = std::hint::black_box(bb(den) == bb(0.0)); // the operand of a compare reads as zero
        let r_wide = std::hint::black_box(f64::from(bb(den))); // promotion of a denormal: zero
        let r_narrow = bb((std::hint::black_box(f64::from(f32::MIN_POSITIVE)) * 0.75) as f32); // demotion to a tiny value: zero
        set(saved);
        assert_eq!(r_den_in.to_bits(), 0x8000_0000);
        assert_eq!(r_exact.to_bits(), 0);
        assert_eq!(r_inexact.to_bits(), 0x8000_0000);
        assert_eq!(r_min, f32::MIN_POSITIVE);
        assert!(r_cmp);
        assert_eq!(r_wide.to_bits(), 0);
        assert_eq!(r_narrow.to_bits(), 0);
        // And without the flush, the same operations keep the denormals.
        assert_ne!(bb(bb(2f32.powi(-100)) * bb(2f32.powi(-27))).to_bits(), 0);
    }
}
