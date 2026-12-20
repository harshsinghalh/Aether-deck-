# Process audio on Windows

Create `ProcessAudio::open(pid)` on a dedicated MTA worker only after confirming which game or emulator the player has selected. The source is the process and its descendants. WASAPI process loopback requires Windows build 20348 or later. Activation failures stop capture. No microphone or whole-system loopback fallback is attempted.

Call `pump` frequently on the same thread. It drains one available WASAPI packet and may emit multiple 5 ms Opus units. Use the QPC microsecond stamp from each callback with `aether_capture_win::qpc_us` on the video side. Send the borrowed bytes immediately or copy them into a locked queue before returning. A timestamp error drops the packet and forces a new clock anchor. A gap discards any partially collected frame. Stop on capture error and destroy the encoder when changing process or session.

PCM is interleaved stereo i16 at 48 kHz. Opus uses restricted low delay at 128 kbps. The encoder requests in-band FEC but 5 ms CELT packets cannot carry SILK redundancy. Use transport parity or decoder loss concealment as appropriate. The sample clock bounds timestamp corrections to 0.1%. It does not establish the two-hour end-to-end AV drift target. The app locks and wipes encoder state, PCM and compressed buffers. System-owned WASAPI storage remains outside that guarantee.

## Reproduce the Windows x64 build from Linux

The tested toolchain is the [LLVM-MinGW UCRT x86-64 Ubuntu 22.04 archive](https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz), SHA-256 `7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be`. Extract the archive into a separate directory and set MINGW_BIN to the absolute path of its bin directory. Bash, make, curl, GNU coreutils and tar are required. The build script verifies the tarball digest before extraction. Its third argument optionally accepts an already downloaded Xiph Opus 1.6.1 source tarball.

Run from the repository root in a new build directory.

```sh
export MINGW_BIN=/absolute/path/to/llvm-mingw/bin
export PATH="$MINGW_BIN:$PATH"
export CC_x86_64_pc_windows_gnu="$MINGW_BIN/x86_64-w64-mingw32-gcc"
export AR_x86_64_pc_windows_gnu="$MINGW_BIN/x86_64-w64-mingw32-ar"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$PWD/crates/aether-audio-win/llvm-mingw-linker.sh"
rustup target add x86_64-pc-windows-gnu
target_dir="${CARGO_TARGET_DIR:-target}"
crates/aether-audio-win/build-libopus.sh "$target_dir/opus-objects" "$target_dir/x86_64-pc-windows-gnu/release"
cargo build --locked --release --target x86_64-pc-windows-gnu -p aether-host-daemon -p aether-power-win -p aether-audio-win -p aether-capture-win
```

The runtime DLL `libopus-0.dll` and `OPUS-LICENSE.txt` must ship next to the host executable in a trusted installation directory. Two independent builds with different build paths and job counts produced SHA-256 `c25baf306fe62feae4982beffe323d49680074e727c496ba06a8dfc527293fb1`. The PE imports contain only KERNEL32 and system CRT modules. The host must be tested on Windows with a real process, timestamps and device before release.
