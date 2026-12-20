#!/usr/bin/env bash
# Run on Linux with NDK r27 or newer. Keep the Rust and JNI libraries together.
set -euo pipefail
src="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$src/../../../../.." && pwd)"
cd "$root"
toolchain="${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$toolchain/aarch64-linux-android29-clang"
export CC_aarch64_linux_android="$CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"
export AR_aarch64_linux_android="$toolchain/llvm-ar"
target="${CARGO_TARGET_DIR:-$root/target}"
dist="${1:-$root/android/app/build/native/arm64-v8a}"
mkdir -p "$dist"
"$src/build-opus.sh" "$root/android/app/build/opus" "$dist"
extra=()
if [[ -n "${AETHER_FEATURES:-}" ]]; then extra+=(--features "$AETHER_FEATURES"); fi
RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-soname,libaether_android_core.so" \
cargo build --locked --release -p aether-android-core --target aarch64-linux-android "${extra[@]}"
cp "$target/aarch64-linux-android/release/libaether_android_core.so" "$dist/"
"$toolchain/aarch64-linux-android29-clang++" -std=c++17 -O2 -Wall -Wextra -Werror \
    -fPIC -shared -static-libstdc++ -fno-exceptions -fno-rtti -fvisibility=hidden \
    -I"$root/crates/aether-android-core/include" "$src/media.cpp" -L"$dist" \
    -Wl,-z,defs,-z,max-page-size=16384,-soname,libaether_media.so \
    -laether_android_core -lmediandk -landroid -laaudio -o "$dist/libaether_media.so"
