#!/usr/bin/env bash
# Linux synthetic test only. Each iteration starts a fresh pair of endpoints.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=${CARGO_TARGET_DIR:-target}
cargo build --release --locked -p aether-loopback -p net-chaos
player=$(cargo test --no-run --locked -p aether-android-core --features network --lib --message-format json |
    python3 -c 'import json,sys
print(next(o["executable"] for o in map(json.loads,sys.stdin) if o.get("executable") and o["target"]["name"]=="aether_android_core"))')
for ((i=1;i<=${1:-100};i++)); do
    echo "Cycle $i"
    "$player" paired_android_player_media_and_ten_contacts | grep -F '1 passed; 0 failed'
    "$out/release/net-chaos"
    "$out/release/aether-loopback"
    echo "Completed $i"
done
