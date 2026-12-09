#!/usr/bin/env bash
# Watch GitHub issue 7Wdev/hushpeer#1 for comments from anyone but T-Caster.
# Never misses one: the id of the last handled comment is kept in .live/issue1-last-id,
# and every pass handles all comments with a higher id (pauses and restarts included).
# Each new comment is printed (for the orchestrator's Monitor) and posted to the live feed.
# Single instance: a new watcher stops any older one (recorded in .live/issue-watch.pid),
# so a loop left behind by an expired Monitor can never swallow comments.
root="$(cd "$(dirname "$0")/../.." && pwd)"
f="$root/.live/issue1-last-id"
pidf="$root/.live/issue-watch.pid"
api="repos/7Wdev/hushpeer/issues/1/comments?per_page=100"
mkdir -p "$root/.live"
if [ -f "$pidf" ]; then old=$(cat "$pidf"); [ -n "$old" ] && kill "$old" 2>/dev/null; fi
echo $$ > "$pidf"
# Exit before the Monitor that started us times out (30 min), so no orphan can outlive it
# and swallow comments; the next watcher catches up from the saved id.
end=$(( $(date +%s) + ${WATCH_SECONDS:-1680} ))
while [ "$(date +%s)" -lt "$end" ]; do
  [ "$(cat "$pidf" 2>/dev/null)" = "$$" ] || exit 0
  last=$(cat "$f" 2>/dev/null || echo 0)
  max=$(gh api "$api" --paginate --jq '.[].id' 2>/dev/null | sort -n | tail -1) || { sleep 60; continue; }
  if [ -n "$max" ] && [ "$max" -gt "$last" ]; then
    gh api "$api" --paginate --jq ".[] | select(.id > $last) | select(.user.login != \"T-Caster\") | \"COMMENT from \(.user.login) at \(.created_at): \(.body | gsub(\"\n\"; \" \") | .[0:700])\"" 2>/dev/null |
    while IFS= read -r line; do
      echo "$line"
      short=$(printf '%s' "$line" | sed -E 's/^COMMENT from [^:]+:[0-9:TZ-]+: //; s/\*\*//g' | cut -c1-160)
      "$root/tools/live/say.sh" friend "$short"
    done
    echo "$max" > "$f"
  fi
  sleep 60
done
