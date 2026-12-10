//! Which firmware code runs SH-4 FPU arithmetic, and how often round-to-zero would give a
//! different result from round-to-nearest. Interpreter only (no JIT), the `det_render` script.
//!
//!   fpu_probe <package.zip> <cache-dir> <seconds> [top N]
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]

use std::collections::HashMap;
use std::path::Path;

use machine::dsp::CPU_HZ;
use machine::Machine;
use sh4::decode::{decode, Op};
use vxt_engine::{cache, setup, Options};

const PATCHES: [usize; 14] = [1, 40, 360, 100, 200, 300, 2, 40, 360, 17, 250, 384, 129, 257];
const PATCH_SECS: f64 = 12.0;

fn secs(t: f64) -> u64 {
    (t * CPU_HZ as f64) as u64
}

/// The `det_render` event script.
fn script(total: f64) -> Vec<(f64, Vec<u8>)> {
    let mut ev: Vec<(f64, Vec<u8>)> = Vec::new();
    const PATTERN: [u8; 8] = [0x30, 0x3c, 0x37, 0x3f, 0x3c, 0x43, 0x37, 0x3e];
    let mut k = 0usize;
    while (k as f64) * PATCH_SECS < total {
        let n = PATCHES[k % PATCHES.len()];
        let t0 = (k as f64) * PATCH_SECS + if k == 0 { 1.0 } else { 0.0 };
        ev.push((t0, vec![0xb0, 0x00, 87]));
        ev.push((t0, vec![0xb0, 0x20, ((n - 1) / 128) as u8]));
        ev.push((t0, vec![0xc0, ((n - 1) % 128) as u8]));
        for (i, c) in [0x3c_u8, 0x40, 0x43].iter().enumerate() {
            ev.push((t0 + 1.0 + 0.01 * i as f64, vec![0x90, *c, 90 + 10 * i as u8]));
            ev.push((t0 + 7.0, vec![0x80, *c, 64]));
        }
        let mut t = t0 + 0.5;
        let mut i = 0usize;
        while t + 0.2 < t0 + PATCH_SECS - 0.3 {
            let note = PATTERN[(i + k) % PATTERN.len()];
            let vel = 60 + ((i * 37 + k * 11) % 67) as u8;
            ev.push((t, vec![0x90, note, vel]));
            ev.push((t + 0.1, vec![0x80, note, 64]));
            if i % 4 == 0 {
                ev.push((t + 0.02, vec![0xb0, 1, ((i * 13 + k * 5) % 128) as u8]));
                ev.push((t + 0.05, vec![0xe0, 0, 0x40 + (i % 8) as u8]));
            }
            t += 0.125;
            i += 1;
        }
        k += 1;
    }
    ev.retain(|e| e.0 < total);
    ev.sort_by(|a, b| a.0.total_cmp(&b.0));
    ev
}

#[derive(Default, Clone, Copy)]
struct Site {
    count: u64,
    /// Single-precision results that round-to-zero would change (estimated in f64).
    inexact: u64,
    double: u64,
}

/// True if the single-precision result of `op` on `a`, `b` (and `c` for FMAC: `a*b+c`) is
/// inexact, i.e. round-to-zero could differ from round-to-nearest.
fn inexact(op: Op, a: f32, b: f32, c: f32) -> bool {
    let (x, y, z) = (f64::from(a), f64::from(b), f64::from(c));
    let exact = match op {
        Op::Fadd => x + y,
        Op::Fsub => x - y,
        Op::Fmul => x * y,
        Op::Fdiv => x / y,
        Op::Fmac => x * y + z,
        Op::Fsqrt => x.sqrt(),
        _ => return false,
    };
    exact.is_finite() && f64::from(exact as f32) != exact
}

/// FIPR the way the interpreter computed it before the hardware model (exact f64 sum, one
/// rounding under FPSCR.RM, DN flush), to count how often the hardware model changes a result.
fn fipr_ieee(a: [u32; 4], b: [u32; 4], rz: bool, dn: bool) -> u32 {
    let flush = |x: u32| if dn && x & 0x7f80_0000 == 0 { x & 0x8000_0000 } else { x };
    let acc: f64 = (0..4).map(|i| f64::from(f32::from_bits(flush(a[i]))) * f64::from(f32::from_bits(flush(b[i])))).sum();
    let r = if rz { sh4::round::cvt32(acc) } else { acc as f32 };
    flush(r.to_bits())
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let (package, cache_dir, total): (&str, &str, f64) = (&raw[0], &raw[1], raw[2].parse().expect("seconds"));
    let top: usize = raw.get(3).map_or(60, |s| s.parse().expect("top N"));
    let opts = Options::default();
    let hash = cache::hash_file(Path::new(package)).expect("hash package");
    let snap = cache::snapshot_path(Path::new(cache_dir), &hash);
    let mut m = Machine::load_state(&snap).expect("snapshot");
    m.idle_skip = opts.idle_skip;
    m.idle_profile = false;
    m.board.dsp_enabled = true;
    m.board.dsp.set_engine(opts.dsp_engine);
    m.board.irl_sources.clear();
    setup::enable_audio(&mut m, opts.audio_period);
    m.board.audio_capture.clear();

    let events = script(total);
    let origin = m.cycles;
    let end = origin + secs(total);
    let mut next = 0usize;
    let mut sites: HashMap<u32, Site> = HashMap::new();
    let mut ops: HashMap<String, (u64, u64)> = HashMap::new();
    let mut per_sec: Vec<u64> = vec![0; total.ceil() as usize + 1];
    let mut steps = 0u64;
    let mut fpscr_seen: HashMap<u32, u64> = HashMap::new();
    let (mut fipr_total, mut fipr_changed, mut fipr_max_ulps) = (0u64, 0u64, 0i64);
    while m.cycles < end {
        while let Some((at, bytes)) = events.get(next) {
            if origin + secs(*at) > m.cycles {
                break;
            }
            m.board.soc.serial_rx_push(1, bytes);
            next += 1;
        }
        let pc = m.cpu.pc;
        if let Ok(raw) = m.cpu.read16(&mut m.board, pc) {
            let op = decode(raw);
            if matches!(
                op,
                Op::Fadd | Op::Fsub | Op::Fmul | Op::Fdiv | Op::Fmac | Op::Fsqrt | Op::Float
                    | Op::Ftrc | Op::Fipr | Op::Ftrv | Op::Fcnvds | Op::Fcnvsd
            ) {
                let fpscr = m.cpu.fpscr;
                *fpscr_seen.entry(fpscr).or_default() += 1;
                let bank = ((fpscr >> 21) & 1) as usize;
                let fr = |i: usize| f32::from_bits(m.cpu.fr[bank][i]);
                let (n, mm) = (usize::from((raw >> 8) & 15), usize::from((raw >> 4) & 15));
                let double = fpscr & (1 << 19) != 0;
                let ix = !double
                    && match op {
                        Op::Fmac => inexact(op, fr(0), fr(mm), fr(n)),
                        Op::Fsqrt => inexact(op, fr(n), 0.0, 0.0),
                        Op::Float => {
                            let v = m.cpu.fpul as i32;
                            (v as f32) as i64 != i64::from(v)
                        }
                        _ => inexact(op, fr(n), fr(mm), 0.0),
                    };
                if op == Op::Fipr {
                    let (vn, vm) = (usize::from((raw >> 10) & 3) * 4, usize::from((raw >> 8) & 3) * 4);
                    let a: [u32; 4] = std::array::from_fn(|i| m.cpu.fr[bank][vm + i]);
                    let b: [u32; 4] = std::array::from_fn(|i| m.cpu.fr[bank][vn + i]);
                    let (rz, dn) = (fpscr & 3 == 1, fpscr & (1 << 18) != 0);
                    let hw = sh4::vector::fipr(a, b, rz, dn);
                    let old = fipr_ieee(a, b, rz, dn);
                    fipr_total += 1;
                    if hw != old {
                        fipr_changed += 1;
                        fipr_max_ulps = fipr_max_ulps.max((i64::from(hw) - i64::from(old)).abs());
                    }
                }
                let s = sites.entry(pc).or_default();
                s.count += 1;
                s.inexact += u64::from(ix);
                s.double += u64::from(double);
                let e = ops.entry(format!("{op:?}{}", if double { ".d" } else { "" })).or_default();
                e.0 += 1;
                e.1 += u64::from(ix);
                per_sec[((m.cycles - origin) / CPU_HZ) as usize] += 1;
            }
        }
        m.run_unit(1);
        steps += 1;
    }
    let _ = m.board.dsp.take_capture();

    let all: u64 = sites.values().map(|s| s.count).sum();
    let all_ix: u64 = sites.values().map(|s| s.inexact).sum();
    println!("{total} s emulated, {steps} steps, {all} FPU arithmetic ops ({:.3} % of steps), {all_ix} inexact single-precision results", 100.0 * all as f64 / steps as f64);
    println!("FPSCR values at FPU ops: {fpscr_seen:x?}");
    println!(
        "FIPR: {fipr_total} executed, {fipr_changed} ({:.2} %) differ between the hardware model and an exact IEEE sum, largest difference {fipr_max_ulps} ulp",
        100.0 * fipr_changed as f64 / fipr_total.max(1) as f64
    );
    let mut ov: Vec<_> = ops.into_iter().collect();
    ov.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    println!("\nby op: count inexact");
    for (name, (c, ix)) in ov {
        println!("  {name:8} {c:12} {ix:12}");
    }
    println!("\nper second:");
    for (i, c) in per_sec.iter().enumerate() {
        print!("{i}:{c} ");
    }
    println!();
    // Regions of 4 KiB, then the top sites with their disassembly.
    let mut regions: HashMap<u32, (u64, u64, usize)> = HashMap::new();
    for (&pc, s) in &sites {
        let r = regions.entry(pc & !0xFFF).or_default();
        r.0 += s.count;
        r.1 += s.inexact;
        r.2 += 1;
    }
    let mut rv: Vec<_> = regions.into_iter().collect();
    rv.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    println!("\nby 4 KiB region: base count inexact sites");
    for (base, (c, ix, n)) in rv.iter().take(top) {
        println!("  {base:08x} {c:12} {ix:12} {n:5}");
    }
    let mut sv: Vec<_> = sites.into_iter().collect();
    sv.sort_by(|a, b| b.1.count.cmp(&a.1.count));
    println!("\ntop sites: pc count inexact double disasm");
    for (pc, s) in sv.iter().take(top) {
        let raw = m.cpu.read16(&mut m.board, *pc).unwrap_or(0);
        println!("  {pc:08x} {:12} {:12} {:8} {}", s.count, s.inexact, s.double, sh4::disassemble(raw, *pc));
    }
    println!("distinct sites: {}", sv.len());
}
