# AetherDeck guest touch daemon

The daemon runs for one approved emulator session. It needs an existing shell-authorized ADB connection to the selected emulator, Android API 29 or higher, a compatible input service and a working ChaCha20-Poly1305 provider. It does not enable debugging, grant permissions, install a package, elevate privileges or open a LAN listener.

## Build and test

Use JDK 21, Android SDK Platform 35 and Android Build Tools 35.0.0. From the repository root, run

```sh
guest-agent/aether-touch-daemon/build.sh
cargo test -p aether-input-win
cargo clippy -p aether-input-win --all-targets -- -D warnings
```

Set `ANDROID_HOME` to the SDK directory. For unpacked SDK tools, `ANDROID_JAR` and `D8` override the default locations. The script compiles the source, runs both JVM test suites, emits `build/aether-touch-daemon.dex` beside this README and rejects binaries of 150,000 bytes or more. The default artifact contains no test classes.

The Rust and JVM tests share vectors for the initial and rotated traffic keys. They check framing and authentication independently of the emulator. The JVM tests cover the ten-pointer action sequence, pressure, ID reuse, malformed input, cancellation, replay and tamper handling. They do not exercise the Android binder or measure injection latency.

## Host integration

1. Have the user select the running local emulator. Supply absolute paths to the trusted platform-tools ADB executable and the built DEX. Obtain the current logical dimensions of the emulator's default display. Reconnect after orientation or resolution changes.
2. Call `aether_input_win::Guest::connect(adb, serial, dex, width, height)` in a blocking task. The serial must be an emulator console serial or an explicit IPv4 loopback endpoint. The caller is responsible for confirming that this target is the intended emulator and that the desired game has focus. The guest can address the entire default display.
3. Pass only decrypted v1 MultiTouch packets to `TouchSession::submit`, along with the authenticated player role, current session state and actual stream or datagram delivery class. Send periodic MOVE snapshots while a finger is stationary. A 50 ms interval allows for two missed heartbeats before the 150 ms deadline.
4. Call `disconnect` on pause, loss of authorization, disconnect or target change. The watchdog independently cancels active contacts after a stall. A closed path requires a new connection. Teardown attempts to remove only this process's ADB forward and randomly named DEX. An unavailable emulator or abrupt process death can leave the code file behind.

## Local transport

The host starts a single authorized shell process, pushes the DEX to a random path in the emulator's local temporary directory and makes the DEX read-only. ADB assigns a loopback TCP port forwarded to a random Android abstract socket. The guest accepts one shell or root ADB peer. The host sends a per-launch 32-byte secret through the process's standard input, separate from the forwarded channel. The host and guest must trust the local OS, ADB server, adbd and the approved emulator. An administrator or a compromised ADB service is outside this boundary.

The host sends a 32-byte random challenge C on the forwarded connection. HMAC-SHA256 with the launch secret covers a one-byte purpose followed by C. Purpose 0 authenticates the guest, 1 authenticates the host, 4 acknowledges cipher availability and 2 derives the one-way traffic key. These operations are independent of the phone's Noise and QUIC session.

Each forwarded record has the v1 stream envelope with a two-byte big-endian sealed length, four-byte big-endian epoch, eight-byte big-endian counter, 16-byte tag and encrypted inner v1 MultiTouch packet. ChaCha20-Poly1305 uses the epoch and counter as its nonce and ASCII `AetherDeck/1 guest` as associated data. The receiver requires exact next counters. Before 100,000,000 bytes are exceeded or on the first send after 60 seconds, the sender increments the epoch, derives the next key using HMAC-SHA256 over byte 3 and the new big-endian epoch under the old key, and resets the counter. A failed check closes the connection. Secret storage in Rust uses locked memory. JVM key arrays are explicitly cleared on exit, but JCA internals and VM copies do not have a proven memory-lock guarantee.

The guest validates all contacts before dispatch. Pointer IDs stay stable while pointer indices move as fingers lift. The first down establishes Android uptime for the gesture. The process recycles each MotionEvent. A missing or denied system input API is a failure. The host must never silently redirect a failed guest session to another window.
