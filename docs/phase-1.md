# Contract freeze • v1

Reproduce from the Phase 1 commit with Rust 1.94.0, a JDK and an Android NDK. The root lockfile records exact package checksums. The checks below are also useful on a later checkout. Later commits can add tests and platform dependencies.

```sh
cargo check --workspace --locked
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo audit
rustup target add x86_64-pc-windows-msvc aarch64-linux-android
cargo check --workspace --target x86_64-pc-windows-msvc --target aarch64-linux-android --locked
cd crates/aether-android-core
gcc -std=c11 -Werror -Wall -Wextra -Iinclude -I"$JAVA_HOME/include" -I"$JAVA_HOME/include/linux" -fsyntax-only tests/header.c
g++ -std=c++17 -Werror -Wall -Wextra -Iinclude -I"$JAVA_HOME/include" -I"$JAVA_HOME/include/linux" -fsyntax-only tests/header.c
"$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android29-clang" -std=c11 -Werror -Wall -Wextra -Iinclude -fsyntax-only tests/header.c
```

## Evidence from Linux x86-64

- Workspace checks, formatting and Clippy completed without warnings. Windows MSVC x64 and Android ARM64 cross-checks succeeded for the three contract crates.
- 20 workspace tests passed. Eight cover wire and state behavior, ten cover memory and security, and two cover the Android contracts. The UniFFI parser accepts the UDL. The C and C++ header consumers compile with the JDK 21 headers, and the C consumer also compiles with Android NDK r27d targeting API 29.
- RustSec database d1dd20eee, 1,662 advisories. Initial resolution included curve25519-dalek 4.1.3 subject to RUSTSEC-2026-0620 on affected builds. Updated ed25519-dalek and x25519-dalek to 3, with curve25519-dalek 5.1.0. A repeat scan of the 95 locked packages reported no vulnerabilities.
- The audit checks known advisories. It cannot certify protocol composition, side-channel resistance, system-wide erasure, or third-party library correctness. Hardware-backed key custody, actual device performance and release signing have separate gates.

The UDL describes a control contract. Schema validation alone does not produce a functioning handset. Android integration must supply and exercise those methods before shipping.
