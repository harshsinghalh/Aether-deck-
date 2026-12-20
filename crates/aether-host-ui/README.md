# AetherDeck companion

Place `aether-host-ui.exe`, `aether-host-daemon.exe`, `libopus-0.dll` and `OPUS-LICENSE.txt` in the same trusted directory. Use a supported Windows x64 PC with a hardware H.264 encoder and process loopback support. Keep pairing codes away from spectators.

1. Launch `aether-host-ui.exe`. It queries local interfaces and visible, restored windows. No stream starts at launch.
2. Select the intended game by title and process ID. Supported running emulator processes appear first. Open or restore missing windows and choose **Refresh**.
3. Choose the private IPv4 address of the interface connected to the phone. The picker also lists private VPN and virtual adapter addresses, so confirm the network.
4. Check **Capture resolution**. The default matches the window's Windows Graphics Capture dimensions. Selecting a preset asks before resizing the source window. Accepted changes to window size persist. If a game refuses exact dimensions, set its window size in the game's settings and refresh.
5. Choose 60, 90, 120 or 144 frames per second. The rate is a request and actual performance depends on the source, hardware and link.
6. Choose **Pair handheld**, review the window, process, address and permissions, and approve the prompt. The companion rechecks these values, then starts the local host in its own visible console. Scan the QR code, compare both codes, and type the phone's code in the terminal. Bring the game to the foreground within 15 seconds after approval.
7. Press **Ctrl+C** in the host terminal to stop. Closing the companion alone leaves the separate host process running after confirmation.

The companion uses window-targeted video, process-tree audio and foreground Windows touch. For emulator management, APK installation, guest touch selection and profile import see [Game controls](../../docs/game-controls.md). Private-display routing, AC lid override and spectator controls are not exposed by the picker. The current UI uses native Win32 controls, DWM title styling and owner-drawn GDI surfaces. The HLSL files have a separate validation path and are not loaded by this executable.

## Build and verification

From the workspace root use a Windows Rust toolchain or follow the [LLVM-MinGW setup](../aether-audio-win/README.md) for cross-compilation.

```sh
cargo test --locked -p aether-host-ui
cargo clippy --locked -p aether-host-ui --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo build --locked -p aether-host-ui -p aether-host-daemon --release --target x86_64-pc-windows-gnu
```

Portable tests validate dimensions, rates, private addresses, handles, command arguments, control imports and coordinate conversions. The release executable is a PE32+ Windows GUI application. Windows interaction, screen rendering, actual capture and QR pairing require a hardware acceptance run.
