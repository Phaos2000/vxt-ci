# VXT engine CI

This repository is a public GitHub Actions test harness for the non-plugin VXT emulator workspace.

It contains the CPU, board, DSP, storage and headless engine crates, plus their tests. It is not a plugin distribution and does not build or publish plugin bundles.

## Deliberate scope

This repository intentionally excludes:

- The VXT plugin workspace and its Screen/LCD GUI implementation.
- Plugin GUI artwork, fonts, screenshots and documentation images.
- Roland V-Synth XT operating-system images, firmware, ROMs, dumps, samples and user-provided packages.
- Private source, credentials, private test logs and unreleased binaries.

The Actions workflow runs without setting `VSYNTH_XT_ZIP`, `VXT_SNAP`, or other firmware/snapshot inputs. Tests that require a user's own Roland package or boot snapshot are skipped or ignored by their normal test contracts. No firmware is downloaded, cached or uploaded.

## Run locally

Requires Rust 1.97 or newer and the platform development libraries required by winit, softbuffer and cpal.

```sh
cargo test --workspace --locked --jobs 2
```

The public workflow runs the same command on Windows, macOS and Linux. Matrix concurrency and Cargo build parallelism are both capped at two.

## Provenance and licences

This is a fresh, history-free CI snapshot of the non-plugin workspace from [`Phaos2000/vxt`](https://github.com/Phaos2000/vxt), source commit `68a0289b14aeb467cff5d5ab897d9f93325b804c`. It was created without importing that repository's Git history.

Original upstream attribution and third-party notices remain in the source tree. Licensing is per crate and per vendored component; see each `Cargo.toml`, `LICENSE`, and `LICENSE.md`. There is deliberately no blanket root licence overriding those notices. In particular, GPL-3.0-only components retain their GPL terms, and the vendored AsmJit source retains its own licence.

This repository is not affiliated with or endorsed by Roland Corporation. Roland's operating-system images and firmware are not included.
