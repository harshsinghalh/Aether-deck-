# AetherDeck engineering ledger

The lead owns the workspace, lockfile, dependency review, proto, frozen FFI declarations and ADRs. Coordinate changes to these interfaces through the lead. No production mocks, unreviewed unsafe operations, or synthetic measurements presented as hardware results. Never persist pairing, key, or media bytes. Run formatting, workspace tests, and strict Clippy after changes.

| ID | Exclusive scope | State |
|---|---|---|
| 01 | Root, docs/adr, wire, aether-proto, initial ABI declarations | v1 frozen |
| 02 | aether-crypto, threat model, identity bridges | Phase 1 verified |
| 03 | aether-transport, aether-spectator-sfu, tools/net-chaos | Protected LAN stream and QUIC loopback passed on Linux, physical failover open |
| 04 | Capture, audio, power, emulator bridge and host daemon | x64 host, per-package PC storage, emulator app management and control sync built |
| 05 | Windows input and guest-agent | Windows and guest targets built, injection timing pending |
| 06 | Android core after freeze, cpp, engine | ARM64 API 29, session layout handoff and clear on disconnect verified locally |
| 07 | Native user interfaces, motion, shaders, spectator-web | PC editor, library and CFG importer built. Cross-language HUD tests passed |
| 08 | CI, QA, latency harness, fuzzing and audit | Local QA passed, physical checks open |

## Locked decisions

The wire contract is in docs/wire-protocol.md. Android control declarations are in crates/aether-android-core/src/aetherdeck.udl and hot paths in include/aether_jni.h in the same crate. See docs/adr for implementation constraints.

## Release gates

Only record measured results. Physical hardware validation needs Windows graphics, power and input hardware, a supported Android handset and LAN/USB. No production signing credentials are present. Hardware checks remain blocking.

Gate 1 passed on Linux. 20 tests, strict Clippy, RustSec and two cross-target cargo checks. See docs/phase-1.md. Gate 2 passed for an encrypted QUIC loopback with 120 synthetic 1080p frames at 120 Hz and 120 ten-contact reports. Keep synthetic media strictly inside test harnesses. Gate 3 has a clean Kotlin Compose report for layers 2 and 3, strict DXC results and host Skia raster checks. Device shader behavior is unverified. Use docs/engineering-build.md to track the remaining acceptance work. Do not mark integration or release gates complete without evidence.

## Game profiles 0.2.0

PC owns the current saved profile per Android package. Control 7 transfers a complete revision, Control 8 acknowledges after UI application. Local phone edits never overwrite the PC. Native Windows UI, emulator connection, APK installation, real vendor exports and real handset acceptance remain unverified. See docs/game-controls.md and docs/wire-protocol.md.

## Packaged reliability 0.2.1

The 0.2.0 launch crash was reproduced on an Android 15 emulator. The decor view was absent when the activity queried the window insets controller. Request immersive mode only on focus after attaching content. The test APK uses a separate package ID to prevent conflicts with the previous test certificate. The Windows quota regression and repeated isolation tests passed on a GitHub Windows runner. The installer passed repeated installation and host startup checks. Keep package tests separate from physical acceptance, which still requires the actual phone, PC and network. Use the packaged workflow and tools/qa for new builds.
