//! Print the clock setup the firmware left in a booted snapshot: FRQCR (CPU/bus/peripheral clock
//! ratios), the SCI and SCIF baud settings (MIDI runs at 31,250 baud, so the divider the firmware
//! chose tells which peripheral clock it assumes) and the TMU0 period. Used to check the
//! emulator's `CPU_HZ` and peripheral-clock divider against what the OS was written for.
//!
//! ```text
//! cargo run --release -p vxt-engine --example clock_probe -- <snapshot.snap>
//! ```

use machine::Machine;

/// Peripheral clock (Hz) that makes `brr` and the SMR clock select give exactly `baud`.
#[allow(clippy::cast_precision_loss, reason = "probe arithmetic")]
fn pclk_for(baud: f64, smr: u8, brr: u8) -> f64 {
    baud * 64.0 * f64::from(1u32 << (2 * u32::from(smr & 3))) * (f64::from(brr) + 1.0) / 2.0
}

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: clock_probe <snapshot.snap>");
        std::process::exit(2);
    };
    let mut m = Machine::load_state(std::path::Path::new(&path)).expect("snapshot");
    let mut r8 = |a: u32| m.cpu.read8(&mut m.board, a).unwrap_or(0);
    let (smr1, brr1, smr2, brr2) = (r8(0xFFE0_0000), r8(0xFFE0_0004), r8(0xFFE8_0000), r8(0xFFE8_0004));
    let mut r16 = |a: u32| m.cpu.read16(&mut m.board, a).unwrap_or(0);
    let frqcr = r16(0xFFC0_0000);
    let tcr0 = r16(0xFFD8_0010);
    let mut r32 = |a: u32| m.cpu.read32(&mut m.board, a).unwrap_or(0);
    let period_reg = r32(0xFFD8_0008);
    println!("FRQCR {frqcr:04x}");
    println!(
        "SCI  SCSMR1 {smr1:02x} SCBRR1 {brr1} -> Pphi for 31250 baud: {:.3} MHz",
        pclk_for(31_250.0, smr1, brr1) / 1e6
    );
    println!(
        "SCIF SCSMR2 {smr2:02x} SCBRR2 {brr2} -> Pphi for 31250 baud: {:.3} MHz",
        pclk_for(31_250.0, smr2, brr2) / 1e6
    );
    let div = 4u32 << (2 * u32::from(tcr0 & 7).min(4));
    println!(
        "TMU0 TCR {tcr0:04x} TCOR {period_reg} (period {} counts of Pphi/{div}: 1 ms needs Pphi = {:.3} MHz)",
        u64::from(period_reg) + 1,
        f64::from(period_reg + 1) * f64::from(div) * 1000.0 / 1e6
    );
    println!("emulator: CPU_HZ {} steps/s, Pphi modelled as 200 MHz / 3 = 66.667 MHz", machine::dsp::CPU_HZ);
}
