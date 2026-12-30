#!/bin/sh
# Everything that can be checked without a radio: the Rust tests, the Java checks, and the phone's
# program against the PC's over sockets, each as the one that connects. Needs a JDK, no Android SDK.
# About a minute. Run it in this folder: sh selftest.sh
set -eu
W=$(mktemp -d)
P=
trap 'kill $P 2>/dev/null || true; rm -r "$W"' EXIT
trap 'exit 1' INT TERM
cargo test --quiet
cargo build --quiet
BIN=${CARGO_TARGET_DIR:-target}/debug/ble-spike
S=android/app/src/main/java/dev/hushpeer/blespike
javac --release 11 -d "$W" $S/Wire.java $S/Radio.java $S/Out.java $S/Conn.java $S/Tests.java \
    android/selftest/dev/hushpeer/blespike/*.java
J="java -cp $W dev.hushpeer.blespike.SelfTest"
$J

"$BIN" serve tcp=47201,,509 minutes=5 slot=1 >"$W/rust-serve" &
P="$P $!"
$J serve tcp=47202,,182 minutes=5 slot=1 >"$W/java-serve" &
P="$P $!"
sleep 2
$J measure tcp=47203,47201,509 seconds=1 rounds=3 >"$W/java-rust" &
A=$! P="$P $!"
"$BIN" measure tcp=47204,47202,509 seconds=1 rounds=3 >"$W/rust-java" &
B=$! P="$P $!"
wait $A
wait $B
# One device that is served by two programs at once, and two links at once from either side.
$J fan tcp=47205,47201+47202,244 seconds=1 also=serve >"$W/java-fan" &
A=$! P="$P $!"
"$BIN" fan tcp=47206,47201+47202,244 seconds=1 also=serve >"$W/rust-fan" &
B=$! P="$P $!"
wait $A
wait $B
for f in java-rust rust-java java-fan rust-fan; do
    echo "== $f"
    grep '^| ' "$W/$f"
    if grep -E 'stopped early|failed \| [1-9]|[1-9][0-9]* of [0-9]+ frames lost|\| none \|' "$W/$f"; then
        echo "FAILED: $f"
        exit 1
    fi
done
[ "$(grep -c 'RESULT gatt: ' "$W/java-rust")" -ge 20 ] && [ "$(grep -c 'RESULT gatt: ' "$W/rust-java")" -ge 20 ]
[ "$(grep -c 'links at once' "$W/java-fan")" = 12 ] && [ "$(grep -c 'links at once' "$W/rust-fan")" = 12 ]
echo "all of it passed; no number above says anything about Bluetooth"
