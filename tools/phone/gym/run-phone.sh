#!/system/bin/sh
# Self-running phone side of the M4 gym test (tools/phone/gym/README.md). Started over adb with
# `setsid nohup`, so it keeps running after the phone is unplugged. It runs hp-cli with the
# internet overlay only (no LAN discovery), sends one message every INTERVAL seconds to the
# PC contact, and writes timestamped events to events.log and the node trace to trace.log.
# Message texts are synthetic ("gym N"); the trace has stages and counts only.
# Stopping early: create $D/stop. The sender then sends Shutdown, so hp-cli stops gracefully
# (its port mapping is removed) while its output is still being read.
D=/data/local/tmp/hp-gym
cd "$D" || exit 1
. "$D/config"            # CONV, COUNT, INTERVAL
echo "$$" > "$D/pid"

# waits $1 seconds, one at a time, and stops the run if $D/stop appears
nap() {
  n=0
  while [ "$n" -lt "$1" ]; do
    if [ -f "$D/stop" ]; then
      echo '{"cmd":"Shutdown"}'
      sleep 15 > /dev/null
      exit 0
    fi
    sleep 1 > /dev/null
    n=$((n + 1))
  done
}

(
  cat "$D/pass"
  nap 60
  i=0
  while [ "$i" -lt "$COUNT" ]; do
    echo "{\"cmd\":\"SendText\",\"conv\":\"$CONV\",\"text\":\"gym $i\"}"
    i=$((i + 1))
    nap "$INTERVAL"
  done
  nap 300
  echo '{"cmd":"Shutdown"}'
  sleep 15 > /dev/null
) | HP_NODE_TRACE=1 "$D/hp-cli" run --passphrase-stdin --dir "$D/data" --internet --no-discovery --mobile 2>> "$D/trace.log" | while IFS= read -r line; do
  echo "$(date +%s) $line"
done >> "$D/events.log"
echo "$(date +%s) {\"ev\":\"ScriptDone\"}" >> "$D/events.log"
rm -f "$D/pid"
