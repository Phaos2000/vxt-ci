# Notices

This public CI repository is a clean snapshot of the non-plugin Rust workspace from Phaos2000/vxt at source commit:

`68a0289b14aeb467cff5d5ab897d9f93325b804c`

The Git history of the source repository was not imported. The VXT plugin workspace, its Screen/LCD GUI implementation and assets, project screenshots, Roland OS images, firmware, ROMs and user-provided samples are not included.

The repository contains work originating in the VXT emulator project and upstream `zerosize-audio/vxt`, plus third-party components. Preserve all notices in the source files and vendored directories. Licensing is determined by the individual crate manifests and licence files; this document does not replace or override them.

Some crates are declared GPL-3.0-only, including the headless engine and ESP components. The root workspace metadata applies only where individual crates inherit it. Vendored AsmJit retains its separate licence at `crates/esp-native/upstream/asmjit/LICENSE.md`.

No rights to Roland Corporation's operating-system images, firmware, trademarks, screenshots, or other Roland material are granted by this repository.
