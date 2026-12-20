# AetherDeck 0.2.0 · engineering build

A Windows x64 game window streams over a private LAN to an ARM64 Android phone. The current path pairs one player with one window. It uses hardware H.264 with adaptive Reed–Solomon loss recovery, process-tree Opus audio and touch input. It requires no account or public signaling service.

**Use disposable test content on a private network.** The applications have been cross-built. Real Windows-to-phone operation, hardware timing, privacy and release signatures still need verification. The engineering bundle includes unsigned Windows binaries and an Android APK signed with a one-time test certificate. Keep the publisher-signed deployment separate.

## Android apps and game controls

[Set up BlueStacks, install games and transfer your controls](docs/game-controls.md). In the host choose **Android apps** for emulator management, or select a running window and choose the game in **Game controls**. **Import CFG** reads supported BlueStacks tap and D-pad exports. **Edit controls** lets you pick targets from the game preview. Save on the PC to sync the layout and later revisions to the paired phone.

Use the matching 0.2.0 apps. This build has a fresh test certificate. If you installed 0.1.0, you will need to remove that test APK before installing this one. Removing it clears that app's local data. Keep the game itself installed in the emulator.

## First session

1. Use Windows 11 x64 with a supported D3D11 graphics adapter, hardware H.264 encoder and process loopback audio. Open a game in a visible, restored window. Connect an Android 10 or newer ARM64 phone with a hardware AVC decoder to the same private network. Keep both clocks accurate. Guest Wi-Fi isolation and VPN routes may prevent pairing.
2. Extract the complete archive. Keep the Windows executables and Opus DLL together in a trusted folder. Launch **Windows/aether-host-ui.exe**. Select the game by title and process ID, then select your PC's private IPv4 address for the network shared with the phone. Use **Refresh** after restoring a window. Start at 60 fps with even dimensions matching the capture. Resizing changes the source window and requires confirmation.
3. On a test phone, install **Android/AetherDeck-arm64-test.apk**. For an already authorized test device, use the Android SDK command below. The unsigned APK is a build input for your own signing process. The test key was discarded. Android will require removal of this build before installing a version with another signing identity. Removal clears local app data.
4. Choose **Pair handheld** on the PC. Review the destination and capture permissions. A separate terminal shows a single-use QR code. Keep the code private. On Android, choose **Scan PC code** and grant camera access. Compare all six characters on both screens. If they differ, cancel. When they match, enter the phone's code on the PC and tap **Codes match** on the phone.
5. Bring the selected game to the foreground within 15 seconds. Direct touch is the initial mode without a mapped PC profile. Tap the upper handle to reveal status, then tap the pill again or hold it to open the editor. Choose **Controls**, pick a layout, then **Bind targets**. Select each control, drag to the corresponding game target and release. Choose **Done**. Phone edits last for this session. PC profiles persist locally.
6. Press **Ctrl+C** in the host terminal to stop. Closing just the picker can leave the host running. Leaving the phone app ends its session. Pair again with a fresh code.

```sh
adb install Android/AetherDeck-arm64-test.apk
```

**If the stream fails to start**, verify the selected adapter, local firewall policy for the host's private-network UDP traffic, terminal QR visibility, window dimensions and foreground focus. Hardware codec, process audio and locked-memory failures can stop setup. Try a smaller, even-sized window or a lower frame rate. Keep the machine awake and its display on during testing.

## Package guide

| Folder | What it contains |
|---|---|
| Windows | Picker, console host, Opus library and notice, optional guest DEX, separate power recovery helper. Do not launch the helper manually. |
| Android | Test-signed and unsigned variants of the same ARM64 package. |
| Design | Four editable SVG compositions, rendered previews and a local Figma development plugin. These are design references. |
| Source | Rust workspace, native Windows code, Android Kotlin and C++, guest Java, protocol, CI, tests, design sources and spectator code. |
| Verification | Build and test evidence, test signer fingerprint and revision. |

From the extracted AetherDeck folder, run `sha256sum --check SHA256SUMS` with compatible tools to check file integrity. The checksums cannot authenticate the publisher.

## Developers

Run commands in the source root. Use the pinned Rust toolchain, FFmpeg with libx264, ffprobe, Node.js and Python 3. See [Android and QA prerequisites](tools/qa/README.md), [host build](crates/aether-host-ui/README.md), [Opus build](crates/aether-audio-win/README.md) and [guest setup](guest-agent/aether-touch-daemon/README.md).

```sh
cargo fmt --all --check
cargo check --locked --workspace
cargo test --locked --workspace --all-features
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
cargo run --locked -p aether-qa
cargo run --locked --release -p aether-loopback
cargo run --locked --release -p net-chaos
node --test spectator-web/tests/*.mjs
bash android/build-apk.sh
bash guest-agent/aether-touch-daemon/build.sh
```

The optional guest path uses a shell-authorized emulator you control. Run `aether-host-daemon.exe windows` and `aether-host-daemon.exe devices ABSOLUTE_ADB_PATH` to identify it. The syntax is `aether-host-daemon.exe stream LOCAL_IP HWND PID WIDTH HEIGHT FPS ABS_ADB_PATH EMULATOR_SERIAL ABS_GUEST_DEX [--profile PACKAGE]`. The three ADB arguments are a group. Omit all three for foreground Windows touch. Never send input to an unverified target.

Read the [wire specification](docs/wire-protocol.md), [threat model](docs/threat-model.md), [validation report](docs/engineering-build.md) and [timing requirements](tools/latency-harness/README.md) before expanding access. No public release license has been selected for the project. Review dependency notices and distribution rights before redistribution.
