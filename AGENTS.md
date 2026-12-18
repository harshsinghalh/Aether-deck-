# AetherDeck engineering ledger

The lead owns the workspace, lockfile, dependency review, proto, frozen FFI declarations and ADRs. Coordinate changes to these interfaces through the lead. No production mocks, unreviewed unsafe operations, or synthetic measurements presented as hardware results. Never persist pairing, key, or media bytes. Run formatting, workspace tests, and strict Clippy after changes.

| ID | Exclusive scope | State |
|---|---|---|
| 01 | Root, docs/adr, wire, aether-proto, initial ABI declarations | v1 frozen |
| 02 | aether-crypto, threat model, identity bridges | Phase 1 verified |
| 03 | aether-transport, aether-spectator-sfu, tools/net-chaos | Phase 2 underway |
| 04 | Capture, audio, power, emulator bridge and host daemon | Phase 2 underway |
| 05 | Windows input and guest-agent | Phase 2 underway |
| 06 | Android core after freeze, cpp, engine | Phase 2 underway |
| 07 | Native user interfaces, motion, shaders, spectator-web | Awaiting gate 2 |
| 08 | CI, QA, latency harness, fuzzing and audit | Phase 2 underway |

## Locked decisions

The wire contract is in docs/wire-protocol.md. Android control declarations are in crates/aether-android-core/src/aetherdeck.udl and hot paths in include/aether_jni.h in the same crate. See docs/adr for implementation constraints.

## Release gates

Only record measured results. Physical hardware validation needs Windows graphics, power and input hardware, a supported Android handset and LAN/USB. No signing credentials are present. Hardware checks remain blocking.

Gate 1 passed on Linux. 20 tests, strict Clippy, RustSec and two cross-target cargo checks. See docs/phase-1.md. Gate 2 requires encrypted QUIC loopback with 1080p120 synthetic content and ten-finger input. Keep any test generator strictly in the harness.
