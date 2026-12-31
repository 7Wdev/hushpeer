"""How many real messages each way of finding the direction reads right.

    python -I bench.py TEXTS open|sealed|sealed20 [WAYS]

The messages come from TEXTS/chats (`fetch.py`), what they are from `labels.tsv`. Those of `sealed`
and `sealed20` are never to be read, nor anything chosen by their score. WAYS is the built `ways` program.
The percentages weigh each kind of message by how often it occurs in its source and each source
the same, with the 95 % range of 400 draws of the messages.
"""

import collections
import random
import subprocess
import sys

sys.path.insert(0, __file__.rsplit("/", 1)[0] if "/" in __file__ else ".")
from texts import MARKS, key, labels, write

T, HALF = sys.argv[1:3]
WAYS = sys.argv[3] if len(sys.argv) > 3 else __file__.rsplit("chat/", 1)[0] + "target/release/ways"
judged = {k: (source, weight, label) for use, source, weight, label, k in labels() if use == HALF and label != "?"}
rows, missing = [], collections.Counter(source for source, _, _ in judged.values())
for source in sorted(missing):
    try:
        texts = open(f"{T}/chats/{source}.txt", encoding="utf8").read().split("\n")
    except FileNotFoundError:
        continue
    for t in texts:
        if (k := key(t)) in judged and judged[k][0] == source:
            _, weight, label = judged.pop(k)
            missing[source] -= 1
            rows.append((f"{source}|{weight}", label == "R", MARKS.sub("", t[:1]) + t[1:]))
write(f"{T}/real.{HALF}.tsv", rows)
if +missing:
    print("not in TEXTS/chats:", dict(+missing))
out = subprocess.run([WAYS, f"{T}/real.{HALF}.tsv"], capture_output=True, text=True, check=True).stdout.split("\n")
names, by = out[0].split("\t"), collections.defaultdict(lambda: collections.defaultdict(list))
for line in out[1:-1]:
    kind, right = line.split("\t")
    source, weight = kind.split("|")
    by[source][float(weight)].append([int(c) for c in right])


def score(by, way):
    each = []
    for kinds in by.values():
        whole = sum(weight * len(v) for weight, v in kinds.items())
        each.append(sum(weight * sum(r[way] for r in v) for weight, v in kinds.items()) / whole)
    return 100 * sum(each) / len(each)


rng = random.Random(1)
draws = [{s: {w: rng.choices(v, k=len(v)) for w, v in k.items()} for s, k in by.items()} for _ in range(400)]
print(f"{len(rows)} messages of {len(by)} sources")
for way, name in enumerate(names):
    right = sum(r[way] for kinds in by.values() for v in kinds.values() for r in v)
    range_ = sorted(score(d, way) for d in draws)
    lead = sorted(score(d, 0) - score(d, way) for d in draws)
    print(
        f"{name:<44}{right:>5}{score(by, way):7.1f} % [{range_[10]:.1f}, {range_[389]:.1f}]"
        f"   Hushpeer ahead by {lead[200]:+.1f} [{lead[10]:+.1f}, {lead[389]:+.1f}]"
    )
