#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="${ANDROID_HOME:?Set ANDROID_HOME to your Android SDK}"
platform="${ANDROID_JAR:-$sdk/platforms/android-35/android.jar}"
compiler="${D8:-$sdk/build-tools/35.0.0/d8}"
out="${1:-build}"
mkdir -p "$out"
work=$(mktemp -d "$out/build.XXXXXXXX")
javac --release 11 -Xlint:all -Werror -cp "$platform" -d "$work/classes" src/dev/aetherdeck/touch/*.java
javac --release 11 -Xlint:all -Werror -cp "$work/classes" -d "$work/tests" tests/*.java
java -cp "$work/classes:$work/tests" dev.aetherdeck.touch.ContactsTest
java -cp "$work/classes:$work/tests" dev.aetherdeck.touch.ForwardTest
jar --create --file "$work/guest.jar" -C "$work/classes" .
"$compiler" --min-api 29 --release --lib "$platform" --output "$work" "$work/guest.jar"
size=$(wc -c < "$work/classes.dex")
test "$size" -lt 150000
cp "$work/classes.dex" "$out/aether-touch-daemon.dex"
printf 'Verified guest DEX size %s bytes\n' "$size"
