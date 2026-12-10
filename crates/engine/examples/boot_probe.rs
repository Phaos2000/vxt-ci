//! Boot a package the way the engine does and print, every 100 M cycles, what the OS is doing:
//! display writes, a hash of the visible LCD frame, audio DMA blocks and whether the V-Synth OS
//! reads as active. Used to find how many cycles the boot really needs.
//!
//! ```text
//! cargo run --release -p vxt-engine --example boot_probe -- <package.zip> [max-cycles]
//! ```
#![allow(clippy::cast_precision_loss, reason = "probe arithmetic")]

use std::hash::{Hash, Hasher};
use std::time::Instant;

use machine::Machine;
use machine::dsp::DspEngine;
use vxt_engine::setup;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(package) = args.first() else {
        eprintln!("usage: boot_probe <package.zip> [max-cycles]");
        std::process::exit(2);
    };
    let max: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(15_000_000_000);
    let pkg = vsynth_pkg::load(std::path::Path::new(package)).expect("package");
    let xt = matches!(pkg.model, vsynth_pkg::Model::VSynthXt);
    let nand = setup::nand_image(&pkg).expect("nand");
    let mut m = Machine::new(pkg.flash, setup::machine_model(pkg.model), xt.then_some(nand.raw));
    m.board.log_new_io = false;
    m.idle_skip = true;
    m.enable_jit().expect("jit");
    m.set_jit_async(true).expect("jit async");
    m.board.dsp_enabled = true;
    m.board.dsp.set_engine(DspEngine::Native);
    m.board.irl_sources.clear();
    setup::enable_audio(&mut m, setup::AUDIO_PERIOD_CYCLES);
    m.board.audio_capture.clear();

    let t0 = Instant::now();
    let (mut last_writes, mut last_dma, mut last_hash) = (0u64, 0u64, 0u64);
    let mut stable_since = 0u64;
    println!("cycles_M,wall_s,vram_writes,lcd_hash,dma1,os_active,app_state,lcd_stable_since_M");
    while m.cycles < max {
        let target = m.cycles + 100_000_000;
        m.run_cycles(target);
        m.board.dsp.take_capture();
        let vram = m.board.video.vram();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        vram[..320 * 240].hash(&mut h);
        let hash = h.finish();
        if hash != last_hash {
            stable_since = m.cycles;
        }
        let writes = m.board.video.writes;
        let dma = m.board.soc.dmac.stats[1].completed;
        println!(
            "{},{:.1},{},{:016x},{},{},{},{}",
            m.cycles / 1_000_000,
            t0.elapsed().as_secs_f64(),
            writes - last_writes,
            hash,
            dma - last_dma,
            vxt_engine::synth_state::is_vsynth_os_active(&m),
            m.board.ram_value(0x080F_21B4, 4).unwrap_or(u32::MAX),
            stable_since / 1_000_000
        );
        (last_writes, last_dma, last_hash) = (writes, dma, hash);
    }
}
