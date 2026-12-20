# Engineering validation · 0.2.0

**Status**  The Linux checks below passed. The Windows executables and Android application were cross-built here. No supported Windows GPU, Android handset, guest emulator or physical USB link was available for acceptance. These results do not authorize a public release.

## Verified locally

| Check | Evidence | Boundary |
|---|---|---|
| Rust contracts | 98 default workspace tests and 99 with all features. Formatting, workspace checks and strict Clippy passed. | The suites overlap. The first 20 Phase 1 tests are included. |
| Protocol and dependencies | 8,192 property cases per configured proptest plus 25,600 individual byte substitutions. Syntax audit covered 76 Rust files and 708 functions. Cargo audit scanned 261 packages against 1,662 advisories with no reported findings. | This scan cannot prove absence of logic or security flaws. |
| Encrypted local transfer | 1920 × 1080 H.264, 120 frames at 120 Hz. 926 authenticated video datagrams, 885,633 bytes matched. All 120 ten-contact batches arrived, including two reliable edges. No contacts remained down. | Synthetic content created only by the test harness. FFmpeg encoding and decoding, physical input and scanout are outside the transfer timer. |
| Timing variance | The repeat transfer took 993.39 ms with three missed deadlines. Earlier runs ranged from zero to 15 missed deadlines. | Scheduling under load still needs investigation. No physical latency percentile can be inferred. |
| Protected player path | The Android core reconstructed three real H.264 access units from reversed groups and reversed shards with the first original missing in every group. A second encrypted test dropped a packet from the host sender. Additional tests restored frames up to 524,288 bytes, ignored duplicates and rejected late groups. | Linux executed the Rust player through its native queue interface. Final hardware decoding still needs a phone. |
| Parity and port migration | At 5% configured random loss, 105 of 1,856 datagrams dropped. 87 original shards repaired, 64 of 64 blocks recovered. Rebinding on loopback took 0.34 ms including an authenticated round trip. | Separate transport exercise. Changing ports on the same machine cannot prove a physical network handoff. |
| File activity | The Linux observer saw 5,853 calls including 1,221 writes and raised zero findings under its descriptor rules. | Windows, phone, driver and swap behavior remain unmeasured. |
| Handheld | Android 29 minimum, target 35, arm64-v8a. Native symbols, 16 KiB alignment, QR round trip, 15 HUD layouts, gesture routing, cancellation, binding and spring tiers checked. | APK signature scheme v3 with a disposable test identity. No production key was used. |
| Game profiles | The PC importer encoded a JSON example and the Kotlin test mapped the Space key label to the correct 85% × 60% touch point. The encrypted player test sent an initial profile and a live revision with acknowledgments. Five repeat runs passed. Coordinate conversions round-tripped all 65,536 normalized values. | JVM and Linux component tests. No actual vendor export, game, ADB installation or Windows UI execution was available. |
| Compose | AndroidX Runtime composes the touch, controls, editor and status hierarchy. The compiler found zero unstable HUD parameters. The JVM test checked 144 layouts, 17,280 identical updates and disposal. | The UI applies changes through an Android View applier. Video, touch mapping and status updates bypass composition. Test counts do not establish device frame pacing. |
| Shaders | Three HLSL shaders compiled with strict DXC. Three AGSL sources passed host Skia compilation and 12 raster checks. | Windows uses Win32, DWM and GDI. HLSL is not yet connected to DirectComposition. RuntimeShader behavior on Android needs verification. |
| Guest and spectator | Java contact and forwarding tests, 13,144-byte guest DEX and six JavaScript viewer tests. The isolated browser fixture exercised H.264, Opus and revocation over WebTransport. | No production spectator invitations, remote hosting or automatic guest setup. |

See the bundle's Verification folder for the compiler reports, repeat-run logs, dependency inventory and signer details. The Android APK includes notices for related libraries, the Windows folder contains the Opus notice, and the Rust notices collect license files found at the root of each cached registry package. A release requires a separate rights review.

## Remaining implementation

* The direct path pairs one handheld over LAN. The Android client selects adaptive Reed–Solomon video protection. Integrate physical Wi-Fi Direct and USB failover, then test disconnects and sustained loss. Byte recovery in a local test does not establish smooth playback.
* The Windows picker supports a running window and foreground touch. Guest injection needs an explicitly selected, shell-authorized emulator. Complete virtual display routing, power recovery integration, gamepad and gyro mapping, tray behavior and the WinUI/DirectComposition renderer.
* The Kotlin app uses JNI for session control and media. The UniFFI definitions freeze the control contract. Finish the generated control bindings, hardware identity enrollment and per-action biometric approval before enabling privileged features.
* The viewer and fan-out modules require a trusted HTTPS viewer origin, approved connection-bound grants and explicit revocation. Keep public access disabled until the live host is wired and audited.
* Profiles are saved on the PC per package. Phone edits last for one session. Verify this flow using a real emulator export and a handset. Hardware testing is required for refresh rates, supported AVC modes, graphics drivers, camera scanning, audio pacing and locked memory limits.

## Device acceptance

Use disposable content. Record OS builds, hardware, network, refresh mode and tool versions. Preserve aggregate measurements without QR values, addresses, keys, media or touch content. See the [timing harness](../tools/latency-harness/README.md) and [file observation procedure](../tools/qa/README.md).

1. Exercise pairing, mismatch, cancellation, target change, lost focus, rotation, phone backgrounding, re-pair and shutdown. Check that unrelated windows, unrelated audio and stale contacts never cross the session.
2. Measure capture to scanout at 1080p120. The p95 budgets are 18 ms on 5 or 6 GHz LAN and 10 ms on wired USB. Measure ten-contact guest injection at p99 ≤ 3 ms. Validate A/V drift within ±4 ms over two hours.
3. Measure physical handoff within 400 ms with the session preserved. Verify continuous playback at 5% random loss, power recovery and thermal behavior.
4. Check idle tray memory below 25 MB and CPU below 0.5%. Verify zero gameplay recompositions on video and touch layers and frame time p99 below 8.3 ms at 120 Hz.
5. Verify zero persistent media and key writes using Windows Process Monitor and device tracing. Complete endpoint security review, CI matrix, Android lint, release signing, certificate verification and update testing before distribution.
