# Reproducible engineering checks

Run from the workspace root.

```sh
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked -p aether-qa
PROPTEST_CASES=8192 PROPTEST_RNG_SEED=812353 cargo test --locked -p aether-qa --test wire_fuzz
```

The syntax gate parses Rust sources, including platform-specific code and tests. It checks disabled modules, function bodies, prohibited macros and unchecked calls. It also inspects nested macro token trees and separately flags leading task markers in standalone comment lines. Parse errors and symlinks stop the audit. Build output and repository metadata are excluded. Macro expansion, aliases and semantically incomplete functions still require review. A passing syntax gate cannot prove implementation completeness.

The wire tests compare the production parser against an independent byte-level oracle. They exhaust 25,600 byte substitutions in a complete ten-contact frame, fuzz arbitrary and structured records, and compare randomized contact histories against a set model. Adjust the proptest seed to vary the search. Reuse the same seed to reproduce a failing case. These are mutation and property tests without coverage instrumentation.

## Linux file-write observation

On Linux x86-64 with strace 6.x, FFmpeg and ffprobe installed, build first so compiler writes stay outside the trace. Run the built executable under the observer.

```sh
cargo build --locked --release -p aether-loopback
python3 -B tools/qa/test_check_writes.py
python3 tools/qa/check_writes.py "${CARGO_TARGET_DIR:-target}/release/aether-loopback"
```

The observer disables core dumps, follows descendants and consumes strace output through a pipe. It suppresses the program's standard streams and decoded data buffers. The report contains counts only. It rejects successful writable file opens, writes to unrecognized descriptors, writable shared file mappings and selected alternate I/O paths including io_uring. Anonymous pipes, event counters, sockets and /dev/null are allowed. A failed process or a trace without write calls cannot pass. Tracing adds scheduling overhead. Measure latency in a separate run.

Scope is limited to the traced Linux harness and selected syscalls. This cannot certify Windows or Android behavior, swap, hibernation, driver caches or external processes. For release, collect process-tree file operations and mapped-write evidence on the actual endpoints with Windows Process Monitor and Android tracing. Use disposable test media, preserve counts without payloads and review handles opened before the recording interval. Exercise connection, streaming, interruption and disconnect. Validate system crash capture and page lock policies separately.

## Android package

On Linux x86-64, install JDK 21, the JetBrains Kotlin 2.2.21 compiler distribution, Rust's `aarch64-linux-android` target, Android SDK platform 35, build-tools 35.0.0 and NDK r27d. Set `ANDROID_HOME` and `ANDROID_NDK_HOME`, and put `kotlinc` on PATH. The scripts also use standard build tools, curl, tar, zip, unzip and sha256sum. Run `bash android/build-apk.sh` from the root.

The build fetches SHA-256-pinned ZXing Core 3.5.4, R8/D8 8.13.25 and Opus 1.6.1 at build time. AndroidX Compose Runtime, annotations, collections and Coroutines are pinned in android/compose-dependencies.lock. Cache the named downloads in android/app/build/deps for offline use. The desktop runtime and AtomicFU are confined to JVM tests. D8 from the 35.0.0 build-tools package cannot read Kotlin 2.2 metadata. For an offline build with Cargo dependencies already cached, set `AETHER_ZXING_JAR`, `AETHER_R8_JAR` and `AETHER_OPUS_TARBALL` to absolute paths to the corresponding unmodified downloads. The checksums still apply.

The network-enabled ARM64 build checks native exports, ELF segment alignment, a Kotlin and ZXing binary QR round trip, the launcher manifest, packaged ABI, ZIP integrity and 16 KiB library alignment. Output is `android/app/build/outputs/AetherDeck-arm64-unsigned.apk`. It must be signed with a trusted release key before installation. The script never accesses a keystore. The separate guest DEX is built with `bash guest-agent/aether-touch-daemon/build.sh`.

The scanner reads Camera2 luma on a worker, recognizes one binary QR segment, checks the v1 prefix and hands off the 102 bytes for authenticated pairing. The Rust pairing code must still validate destination, pin and proof. Camera and ZXing allocations are outside the Rust locked arena. Test the actual optics, lifecycle, denial and retry behavior, permission revocation, hardware codec output and biometric prompts on a supported phone before release.


## HUD stability

The Kotlin distribution includes the Compose compiler plugin. The APK build runs it against the production HUD and writes its reports under android/app/build/outputs. Run `python3 tools/qa/check_compose.py android/app/build/outputs` to repeat the report check. It requires actual signatures for both planes and the layer node, each restartable, skippable and stable. The compiler can infer unstable classes elsewhere in the app. These classes are outside the parameter list.

Compose Runtime applies discrete HUD structure through a custom Android View applier. The output order is touch, optional controls, optional editor, then status. Input events, decoder frames and telemetry update their own native surfaces directly. A JVM test executes the same composition tree against the desktop runtime and checks each structural change. It cannot replace measuring recompositions, allocations or frame pacing on Android.

## Packaged app stress tests

Use a disposable emulator and a dedicated Windows test account. The Android script sends random touch and button input and clears the emulator log buffer. The Windows script installs and launches the per-user test build. Do not run either on a personal device.

From GitHub Actions, run **Packaged app stress tests** with a published version tag, the APK SHA-256 and the installer SHA-256. Check the digests against your tested local artifacts. Leaving the installer digest empty limits the run to Android. The workflow checks the files before execution. Android uses a Google APIs image with ARM translation. The Windows runner opens the UI, checks its title and responsiveness, starts fresh host processes, then closes the UI. These tests cannot establish performance on a real game, camera, or GPU.

On Linux with FFmpeg, libopus and the Rust workspace prerequisites, run `bash tools/qa/soak.sh 100`. It exercises an encrypted player session with ten contacts, media queues, PC control updates, packet recovery, and a synthetic H.264 loopback on each iteration. Each cycle starts fresh processes. Track missed frame deadlines separately from integrity failures.

For the side-by-side Android test build use `AETHER_PREVIEW=1 bash android/build-apk.sh`. Sign the resulting unsigned APK with your own test key. For Windows, prepare one directory with the files named in `tools/windows-package/setup.nsi` and run `makensis -DPAYLOAD=/absolute/path/to/payload -DDEST=/absolute/path/to/setup.exe tools/windows-package/setup.nsi`. The installer requires NSIS 3 and targets the current user.

For a sustained session, run `cargo test --locked --release -p net-chaos sustained_loss_and_reordering -- --ignored --nocapture`. This sends 32,768 blocks with a reproducible loss and reorder pattern. The test checks recovered bytes against each original and compares the count of missing blocks with the number for which the sender delivered fewer shards than required. A passing test can still report missing blocks when loss exceeds parity.

After the Android build, run `bash tools/qa/hud-soak.sh` to exercise the Kotlin controls and Compose HUD in one JVM. It verifies the pinned libraries, runs 1,000 rounds under a 128 MiB heap limit, and stops on the first failed assertion.
