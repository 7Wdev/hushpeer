#!/bin/sh
# run.sh WIDTH N [EVERY_MS [DEAD [RTT]]]: one network and one client; several may run beside each other. Needs root (for
# the network namespace), iproute2 and python3.
set -e
here=$(cd "$(dirname "$0")" && pwd)
bin=${CARGO_TARGET_DIR:-$here/target}/release/dht-load
exec unshare -n sh -c '
ip link set lo up
ip route add local 0.0.0.0/0 dev lo
out=$(mktemp)
python3 "$1/net.py" 6881 "$6" "$7" >"$out" &
until grep -q ready "$out"; do sleep 0.2; done
"$2" 6881 "$3" "$4" "$5"
wait
grep -v ready "$out"
rm "$out"
' sh "$here" "$bin" "$1" "$2" "${3:-0}" "${4:-45}" "${5:-110}"
