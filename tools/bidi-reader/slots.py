"""Requests with the phrases they share exchanged, for nine languages in Latin script and four
written from the right: mix.slots.tsv.

    python -I slots.py TEXTS MASSIVE
"""

import json
import random
import re
import sys

TEXTS, MASSIVE = sys.argv[1:3]
rng = random.Random(18)
SLOT = re.compile(r"\[\s*(\w+)\s*:\s*([^\]]+?)\s*\]")
RTL = re.compile("[\u0590-\u08ff]")
LAT = re.compile("[A-Za-z\u00c0-\u024f]")


def load(l):
    return {
        r["id"]: r for r in map(json.loads, open(f"{MASSIVE}/{l}.jsonl", encoding="utf8")) if r["partition"] == "train"
    }


L = {l[:2]: load(l) for l in ("en-US", "fr-FR", "es-ES", "de-DE", "it-IT", "pt-PT", "tr-TR", "nl-NL", "id-ID")}
R = {l[:2]: load(l) for l in ("ar-SA", "he-IL", "fa-IR", "ur-PK")}
out = set()
for r, d in R.items():
    for l, e in L.items():
        for i in d:
            if i not in e or rng.random() > (0.5 if l == "en" else 0.3):
                continue
            a = dict(SLOT.findall(d[i]["annot_utt"]))
            b = dict(SLOT.findall(e[i]["annot_utt"]))
            same = [k for k in a if k in b and RTL.search(a[k]) and not LAT.search(a[k]) and LAT.search(b[k])]
            if not same:
                continue
            for y, (t, v) in ((1, (d[i]["annot_utt"], b)), (0, (e[i]["annot_utt"], a))):
                k = set(rng.sample(same, rng.randint(1, len(same))))
                x = " ".join(SLOT.sub(lambda m: v[m[1]] if m[1] in k else m[2], t).split())
                if RTL.search(x) and LAT.search(x):
                    out.add((f"s{r}-{l}", y, x))
open(f"{TEXTS}/mix.slots.tsv", "w", encoding="utf8").write("".join("%s\t%d\t%s\n" % x for x in sorted(out)))
print(len(out))
