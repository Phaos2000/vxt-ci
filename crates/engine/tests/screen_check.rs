//! Opt-in check of the PATCH PLAY screen's drawing: the firmware redraws it once under the
//! interpreter and once under the JIT, from the same snapshot and the same panel input. The two
//! video RAMs must match.
//!
//! ```text
//! VXT_SNAP=<boot snapshot .snap> VXT_SHOT_OUT=<folder> \
//!     cargo test --release -p vxt-engine --test screen_check -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};

use machine::panel::Switch;
use machine::Machine;

/// SH-4 cycles per second (the panel's 8 ms touch period is 1 920 000 cycles).
const HZ: u64 = 240_000_000;
const W: usize = 320;
const H: usize = 240;

struct Run {
    vram: Vec<u8>,
    fb: Vec<u32>,
}

fn redraw(snap: &Path, jit: bool) -> Run {
    let mut m = Machine::load_state(snap).expect("load snapshot");
    if jit {
        m.enable_jit().expect("JIT");
    }
    let mut at = m.cycles;
    let mut wait = |m: &mut Machine, secs: f64| {
        at += (secs * HZ as f64) as u64;
        m.run_cycles(at);
    };
    // The firmware ignores the panel for a few seconds after a restore.
    wait(&mut m, 5.0);
    // OSC1 tab, then EXIT back to PATCH PLAY, which redraws the whole screen.
    m.set_touch(50.0, 226.0, true);
    wait(&mut m, 0.1);
    m.set_touch(50.0, 226.0, false);
    wait(&mut m, 1.5);
    m.tap_switch(Switch::Exit);
    wait(&mut m, 2.0);
    let mut fb = vec![0u32; W * H];
    m.board.video.render(&mut fb, W, H, 0, W);
    Run { vram: m.board.video.vram().to_vec(), fb }
}

fn write_png(path: &Path, fb: &[u32]) {
    let file = std::fs::File::create(path).expect("png file");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let rgb: Vec<u8> = fb.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    enc.write_header().expect("png header").write_image_data(&rgb).expect("png data");
}

#[test]
#[ignore = "opt-in: set VXT_SNAP to a V-Synth XT boot snapshot"]
fn patch_play_draws_the_same_under_the_interpreter_and_the_jit() {
    let snap = PathBuf::from(std::env::var_os("VXT_SNAP").expect("VXT_SNAP"));
    let interp = redraw(&snap, false);
    let jit = redraw(&snap, true);
    if let Some(dir) = std::env::var_os("VXT_SHOT_OUT").map(PathBuf::from) {
        std::fs::create_dir_all(&dir).expect("output dir");
        write_png(&dir.join("play_interp.png"), &interp.fb);
        write_png(&dir.join("play_jit.png"), &jit.fb);
    }
    let differ = interp.fb.iter().zip(&jit.fb).filter(|(a, b)| a != b).count();
    eprintln!("screen pixels that differ: {differ}");
    assert!(interp.vram == jit.vram, "video RAM differs between the interpreter and the JIT ({differ} screen pixels)");
}
