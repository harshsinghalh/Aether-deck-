#!/usr/bin/env bash
# Run after android/build-apk.sh has populated and verified the pinned dependencies.
set -euo pipefail
cd "$(dirname "$0")/../.."
deps="$PWD/android/app/build/deps"
src=android/app/src/main/java/dev/aetherdeck
suite=android/app/src/test/java/dev/aetherdeck/hud
kotlin="${KOTLIN_HOME:-$(dirname "$(dirname "$(readlink -f "$(command -v kotlinc)")")")}"
stage=$(mktemp -d "android/app/build/hud-stress.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
while read -r digest url; do
    printf '%s  %s\n' "$digest" "$deps/${url##*/}" | sha256sum -c -
done < android/compose-dependencies.lock
unzip -p "$deps/runtime-android-1.7.8.aar" classes.jar >"$stage/runtime.jar"
common="$deps/collection-jvm-1.4.4.jar:$deps/kotlinx-coroutines-core-jvm-1.8.1.jar:$deps/annotation-jvm-1.9.1.jar"
"$kotlin/bin/kotlinc" -Werror -jvm-target 17 -Xplugin="$kotlin/lib/compose-compiler-plugin.jar" \
    -cp "$common:$stage/runtime.jar" "$src"/hud/{ControlMap,HudComposition,PcProfile}.kt \
    "$src/motion/SakugaSpring.kt" "$suite"/{CompositionTest,HudTest,PcProfileTest}.kt -d "$stage/hud.jar"
cat > "$stage/HudSoak.java" <<'JAVA'
import dev.aetherdeck.hud.*;
public class HudSoak {
    public static void main(String[] args) {
        for (int i = 0; i < 1000; i++) {
            HudTestKt.main();
            CompositionTestKt.main();
        }
        System.out.println("1000 passes with 128 MiB max heap");
    }
}
JAVA
java -Xmx128m -cp "$stage/hud.jar:$common:$deps/runtime-desktop-1.7.3.jar:$deps/atomicfu-jvm-0.25.0.jar:$kotlin/lib/kotlin-stdlib.jar" "$stage/HudSoak.java"
