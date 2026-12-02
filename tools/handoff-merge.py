"""Resolve the recurring conflict on docs/HANDOFF.md's "Last updated" line.

Several sessions (UI, implementor, orchestrator) each rewrite that one line, so
rebases conflict there. This keeps the upstream line and appends the local
line's text in brackets. It only touches conflict blocks that consist of a
single "Last updated" line on each side; any other conflict is left for a
human. Usage: python -I tools/handoff-merge.py docs/HANDOFF.md
"""
import re
import sys

path = sys.argv[1]
text = open(path, encoding="utf-8").read()
pattern = re.compile(
    r"<<<<<<< [^\n]*\n(Last updated: [^\n]*)\n=======\n(Last updated: [^\n]*)\n>>>>>>> [^\n]*\n"
)


def merge(m):
    upstream, local = m.group(1), m.group(2)
    local_body = local[len("Last updated: "):]
    return upstream.rstrip() + " [Also: " + local_body + "]\n"


new, n = pattern.subn(merge, text)
open(path, "w", encoding="utf-8", newline="\n").write(new)
left = new.count("<<<<<<<")
print(f"merged {n} Last-updated conflict(s); {left} other conflict(s) left")
sys.exit(1 if left else 0)
