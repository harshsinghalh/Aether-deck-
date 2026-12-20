#!/usr/bin/env bash
# Linux x86_64, JDK 21, Kotlin 2.2.21, NDK r27d, API 35. No signing key is used.
set -euo pipefail
cd "$(dirname "$0")"
app="$PWD/app"
src="$app/src/main"
build="$app/build"
sdk="${ANDROID_HOME:?Android SDK required}"
ndk="${ANDROID_NDK_HOME:?Android NDK required}/toolchains/llvm/prebuilt/linux-x86_64/bin"
platform="${ANDROID_JAR:-$sdk/platforms/android-35/android.jar}"
tools="${ANDROID_BUILD_TOOLS:-$sdk/build-tools/35.0.0}"
if [[ ! -f "$platform" && -z "${ANDROID_JAR:-}" ]]; then platform="$sdk/android-35/android.jar"; fi
if [[ ! -x "$tools/aapt2" && -z "${ANDROID_BUILD_TOOLS:-}" ]]; then tools="$sdk/android-15"; fi
kotlin="${KOTLIN_HOME:-$(dirname "$(dirname "$(readlink -f "$(command -v kotlinc)")")")}"
stdlib="$kotlin/lib/kotlin-stdlib.jar"
test -f "$platform" && test -f "$stdlib" && test -x "$tools/zipalign" || {
    echo 'Missing SDK 35, Kotlin standard library or build-tools.' >&2
    exit 1
}
mkdir -p "$build/deps" "$build/outputs"
stage="$(mktemp -d "$build/package.XXXXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/assets/licenses" "$stage/dex" "$stage/lib/arm64-v8a"
fetch() {
    local url="$1" jar="$2" hash="$3"
    if [[ ! -f "$jar" ]]; then
        curl --retry 2 -fsSL "$url" -o "$stage/download.jar"
        echo "$hash  $stage/download.jar" | sha256sum -c - >/dev/null
        mv "$stage/download.jar" "$jar"
    fi
    echo "$hash  $jar" | sha256sum -c -
}
zxing="${AETHER_ZXING_JAR:-$build/deps/core-3.5.4.jar}"
d8="${AETHER_R8_JAR:-$build/deps/r8-8.13.25.jar}"
fetch 'https://repo.maven.apache.org/maven2/com/google/zxing/core/3.5.4/core-3.5.4.jar' \
    "$zxing" 71de5d89341b5fcf5dd89da7f44e84d825d0e084cdf3ec77c9abe26b0f0ceb13
# The D8 bundled with build-tools 35 predates the Kotlin 2.2 metadata format.
fetch 'https://dl.google.com/dl/android/maven2/com/android/tools/r8/8.13.25/r8-8.13.25.jar' \
    "$d8" 0d4f2f68c4fcbc9434eff122f41feb6fb1d98efd2faa530cec1abacab1cea03d

# Pin runtime, test and compiler inputs. Only the Android runtime enters the APK.
deps="$build/deps"
while read -r digest url; do
    fetch "$url" "$deps/${url##*/}" "$digest"
done < compose-dependencies.lock
for aar in runtime-android-1.7.8 annotation-experimental-1.4.1; do
    unzip -p "$deps/$aar.aar" classes.jar >"$stage/$aar.jar"
done
common=("$deps/collection-jvm-1.4.4.jar" "$deps/annotation-jvm-1.9.1.jar"
        "$deps/kotlinx-coroutines-core-jvm-1.8.1.jar")
android=("${common[@]}" "$stage/runtime-android-1.7.8.jar" "$stage/annotation-experimental-1.4.1.jar"
         "$deps/kotlinx-coroutines-android-1.8.1.jar")
cp_android="$(IFS=:; echo "${android[*]}")"
cp_host="$(IFS=:; echo "${common[*]}"):$deps/runtime-desktop-1.7.3.jar:$deps/atomicfu-jvm-0.25.0.jar"

AETHER_FEATURES=network "$src/cpp/build-arm64.sh" "$stage/lib/arm64-v8a"
for lib in "$stage"/lib/arm64-v8a/*.so; do
    "$ndk/llvm-strip" --strip-unneeded "$lib"
    "$ndk/llvm-readelf" --program-headers -W "$lib" | awk '
        $1 == "LOAD" { count++; if ($NF != "0x4000" && $NF != "0x10000") bad=1 }
        END { if (!count || bad) exit 1 }'
    "$ndk/llvm-nm" -D --defined-only "$lib" | awk '{print $NF}' >>"$stage/symbols"
done
for symbol in Java_dev_aetherdeck_NativeLink_{begin,read,signal,copyProfile,profileApplied} \
              Java_dev_aetherdeck_engine_NativeBridge_{submitTouchFrame,startPlayback,playbackStatus,stopPlayback} \
              aether_poll_video_nal aether_pull_audio_pcm \
              opus_decode opus_decoder_init opus_decoder_get_size opus_packet_get_nb_samples; do
    grep -Fxq "$symbol" "$stage/symbols" || { echo "Missing native symbol $symbol" >&2; exit 1; }
done
for asset in keep.jpg fonts/Inter.ttf fonts/Inter-OFL.txt shaders/{liquid_glass_lens,border_beam,helix_ribbon}.agsl; do
    test -s "$src/assets/$asset" || { echo "Missing asset $asset" >&2; exit 1; }
done
cp -R "$src/assets/." "$stage/assets/"
cp "$stage/lib/OPUS-COPYING" "$stage/assets/licenses/"
cp "$kotlin/license/LICENSE.txt" "$stage/assets/licenses/Apache-2.0.txt"
cp "$kotlin/license/NOTICE.txt" "$stage/assets/licenses/Kotlin-NOTICE.txt"
printf '%s\n' 'ZXing Core 3.5.4, copyright ZXing authors, Apache License 2.0.' \
    'Kotlin standard library 2.2.21, copyright JetBrains and contributors, Apache License 2.0.' \
    'AndroidX Compose Runtime 1.7.8, Collection 1.4.4, Annotation 1.9.1 and Annotation Experimental 1.4.1, Android Open Source Project, Apache License 2.0.' \
    'Kotlinx Coroutines Core and Android 1.8.1, JetBrains and contributors, Apache License 2.0.' \
    >"$stage/assets/licenses/Libraries.txt"
# The preview APK has its own application ID so a disposable signing
# certificate cannot conflict with an installed engineering build.
package_args=()
if [[ "${AETHER_PREVIEW:-0}" == 1 ]]; then
    package_args+=(--rename-manifest-package dev.aetherdeck.preview021)
fi
"$tools/aapt2" link "${package_args[@]}" -I "$platform" --manifest "$src/AndroidManifest.xml" \
    -A "$stage/assets" -o "$stage/package.apk"
reports="$stage/compose-reports"
mkdir -p "$reports" "$build/outputs"
"$kotlin/bin/kotlinc" -Werror -jvm-target 17 -Xplugin="$kotlin/lib/compose-compiler-plugin.jar" \
    -P "plugin:androidx.compose.compiler.plugins.kotlin:reportsDestination=$reports" \
    -P "plugin:androidx.compose.compiler.plugins.kotlin:metricsDestination=$reports" \
    -cp "$platform:$zxing:$cp_android" "$src/java" -d "$stage/app.jar"
python3 ../tools/qa/check_compose.py "$reports"
cp "$reports"/* "$build/outputs/"
jar tf "$stage/app.jar" >"$stage/classes"
for name in MainActivity NativeLink QrScanner; do
    grep -Fxq "dev/aetherdeck/$name.class" "$stage/classes" || { echo "Missing $name" >&2; exit 1; }
done
"$kotlin/bin/kotlinc" -Werror -jvm-target 17 -cp "$platform:$zxing:$stage/app.jar:$cp_android" \
    "-Xfriend-paths=$stage/app.jar" ../tools/qa/PairingQrTest.kt "$app/src/test/java/dev/aetherdeck/hud" -d "$stage/tests.jar"
java -cp "$stage/tests.jar:$stage/app.jar:$zxing:$stdlib" dev.aetherdeck.PairingQrTestKt
java -cp "$stage/tests.jar:$stage/app.jar:$stdlib" dev.aetherdeck.hud.HudTestKt
cargo run --quiet --locked -p aether-host-ui --example profile-check | \
    java -cp "$stage/tests.jar:$stage/app.jar:$stdlib" dev.aetherdeck.hud.PcProfileTestKt

java -cp "$stage/tests.jar:$stage/app.jar:$stdlib:$cp_host" dev.aetherdeck.hud.CompositionTestKt

java -cp "$d8" com.android.tools.r8.D8 --release --map-diagnostics warning error \
    --min-api 29 --lib "$platform" --output "$stage/dex" "$stage/app.jar" "$stdlib" "$zxing" "${android[@]}"
(
    cd "$stage"
    # Normalize ZIP entry timestamps to keep repeated package builds comparable.
    export TZ=UTC
    touch -d @946684800 lib/arm64-v8a/*.so dex/classes*.dex
    # D8 emits classes only. Preserve the Android dispatcher providers too.
    unzip -qo "$deps/kotlinx-coroutines-android-1.8.1.jar" 'META-INF/services/*'
    grep -Fq 'kotlinx.coroutines.android.AndroidDispatcherFactory' META-INF/services/kotlinx.coroutines.internal.MainDispatcherFactory
    touch -d @946684800 META-INF/services/*
    zip -q -0 -X package.apk lib/arm64-v8a/*.so META-INF/services/*
    zip -q -0 -X -j package.apk dex/classes*.dex
)
"$tools/zipalign" -P 16 4 "$stage/package.apk" "$stage/aligned.apk"
"$tools/zipalign" -c -P 16 4 "$stage/aligned.apk"
unzip -tq "$stage/aligned.apk"
"$tools/aapt2" dump badging "$stage/aligned.apk" >"$stage/badging"
grep -F "launchable-activity: name='dev.aetherdeck.MainActivity'" "$stage/badging"
grep -F "native-code: 'arm64-v8a'" "$stage/badging"
output="$build/outputs/AetherDeck-arm64-unsigned.apk"
mv "$stage/aligned.apk" "$output"
sha256sum "$output"
