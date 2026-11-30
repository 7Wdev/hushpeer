#!/usr/bin/env bash
# Run a long command with its output streamed to .live/status.log.
# Usage: tools/live/run.sh "<who>" "<what it does>" <command...>
# Prints the output as usual and returns the command's exit code.
root="$(cd "$(dirname "$0")/../.." && pwd)"
who="$1"; what="$2"; shift 2
"$root/tools/live/say.sh" "$who" "START: $what"
start=$(date +%s)
"$@" 2>&1 | while IFS= read -r l; do printf '%s\n' "$l"; printf '           %s\n' "$l" >> "$root/.live/status.log"; done
rc=${PIPESTATUS[0]}
secs=$(( $(date +%s) - start ))
if [ "$rc" -eq 0 ]; then res="done"; else res="FAILED (exit $rc)"; fi
"$root/tools/live/say.sh" "$who" "$res in ${secs}s: $what"
exit "$rc"
