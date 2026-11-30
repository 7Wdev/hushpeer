#!/usr/bin/env bash
# Live progress for the owner. Usage: tools/live/say.sh "<who>" "<one plain line>"
# Appends to .live/status.log (shown in a PC window) and, if a phone is on adb,
# updates one notification on it. Never fails the caller.
root="$(cd "$(dirname "$0")/../.." && pwd)"
mkdir -p "$root/.live"
who="${1:-?}"; msg="${2:-}"
line="$(date '+%H:%M:%S') [$who] $msg"
echo "$line" >> "$root/.live/status.log"
if command -v adb >/dev/null 2>&1 && adb get-state >/dev/null 2>&1; then
  safe="$(printf '%s' "$msg" | tr -d "'\"\`\\\\\$")"
  timeout 5 adb shell "cmd notification post -S bigtext -t 'Hushpeer: $who' hushpeer-$who '$safe'" >/dev/null 2>&1 || true
fi
exit 0
