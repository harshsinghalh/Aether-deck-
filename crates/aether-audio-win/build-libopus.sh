#!/usr/bin/env bash
# Build Xiph Opus for Windows x64, including the redistribution notice.
# Usage: ./build-libopus.sh BUILD_DIR DEST_DIR [opus-1.6.1.tar.gz]
# Set MINGW_BIN to the bin/ directory in the llvm-mingw UCRT distribution.
set -euo pipefail
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1768435200
build=${1:?choose an empty build directory}
dest=${2:?choose the Windows deployment directory}
archive=${3:-}
if [[ -n ${MINGW_BIN:-} ]]; then
    export PATH="$(realpath "$MINGW_BIN"):$PATH"
fi
target=x86_64-w64-mingw32
for tool in gcc ar ranlib strip objdump; do command -v "$target-$tool" >/dev/null; done
mkdir -p "$build" "$dest"
build=$(realpath "$build")
dest=$(realpath "$dest")
mkdir "$build/source" "$build/objects"
if [[ -z "$archive" ]]; then
    archive="$build/opus-1.6.1.tar.gz"
    curl -fsSL --proto '=https' --proto-redir '=https' https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz -o "$archive"
fi
printf '%s  %s\n' 6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1 "$archive" | sha256sum -c -
tar xzf "$archive" --strip-components=1 -C "$build/source"
cd "$build/objects"
export CC="$target-gcc" AR="$target-ar" RANLIB="$target-ranlib"
export CFLAGS="-O3 -ffile-prefix-map=$build=. -fdebug-prefix-map=$build=."
export LDFLAGS="-Wl,--no-insert-timestamp"
../source/configure --host="$target" --enable-shared --disable-static --disable-doc --disable-extra-programs
make -j"${JOBS:-2}" libopus.la
dll=.libs/libopus-0.dll
"$target-strip" --strip-unneeded "$dll"
"$target-objdump" -p "$dll" > pe.txt
for symbol in opus_encoder_get_size opus_encoder_init opus_encoder_ctl opus_encode; do
    grep -Eq "[[:space:]]$symbol$" pe.txt
done
install -m 755 "$dll" "$dest/libopus-0.dll"
install -m 644 ../source/COPYING "$dest/OPUS-LICENSE.txt"
sha256sum "$dest/libopus-0.dll"
