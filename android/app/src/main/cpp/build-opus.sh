#!/usr/bin/env bash
# Build-time fetch only. For offline builds set AETHER_OPUS_TARBALL.
set -euo pipefail
toolchain="${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin"
export PATH="$toolchain:$PATH"
build="${1:?Build directory required}"
dest="${2:?Native library directory required}"
mkdir -p "$build" "$dest"
dest="$(cd "$dest" && pwd)"
pkg=opus-1.6.1
archive="${AETHER_OPUS_TARBALL:-$build/$pkg.tar.gz}"
if [[ ! -f "$archive" ]]; then
    curl -fsSL "https://downloads.xiph.org/releases/opus/$pkg.tar.gz" -o "$archive"
fi
echo "6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1  $archive" | sha256sum -c -
if [[ ! -f "$build/$pkg/configure" ]]; then tar -xzf "$archive" -C "$build"; fi
cd "$build/$pkg"
export CC=aarch64-linux-android29-clang AR=llvm-ar RANLIB=llvm-ranlib NM=llvm-nm STRIP=llvm-strip
export CFLAGS="-O3 -fPIC -fstack-protector-strong"
if [[ ! -f Makefile ]]; then
    ./configure --host=aarch64-linux-android --disable-shared --enable-static \
        --disable-doc --disable-extra-programs --enable-hardening
fi
make -j"${CARGO_BUILD_JOBS:-4}" libopus.la
# Pull the decoder and its transitive dependencies only. Keep a unique SONAME
# so the application cannot accidentally select an Android platform library.
"$CC" -shared -Wl,-z,defs,-z,max-page-size=16384,-soname,libaether_opus.so \
    -Wl,-u,opus_decoder_init,-u,opus_decoder_get_size,-u,opus_decode \
    .libs/libopus.a -lm -o "$dest/libaether_opus.so"
llvm-readelf --dyn-syms "$dest/libaether_opus.so" | grep -E ' opus_decode$'
cp COPYING "$dest/../OPUS-COPYING"
