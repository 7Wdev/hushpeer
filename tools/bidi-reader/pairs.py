"""Short English sentences and their translations, cleaned: pairs.<lang>.tsv (id, English, translation).

    python -I pairs.py TEXTS MASSIVE

TEXTS holds en-ar.tsv and en-ur.tsv (README.md) and receives the results; MASSIVE is the folder of
its .jsonl files, as tools/intent-texts.py unpacks them.
"""

import json
import random
import re
import sys

TEXTS, MASSIVE = sys.argv[1:3]
RTL = re.compile("[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufeff]")
LAT = re.compile("[A-Za-z]")


def en(s):
    s = re.sub(r" (?=(?:'(?:s|t|re|m|ve|ll|d)|n't)\b)", "", s)
    s = re.sub(r" +([,.;:!?%)])", r"\1", s)
    s = re.sub(r"([($]) +", r"\1", s)
    return " ".join(s.replace("--", " - ").split())


def fo(s):
    s = re.sub(r" +([,.;:!?%)،؛؟۔])", r"\1", s.replace("\u200f", "").replace("\u200e", ""))
    return " ".join(s.split())


rng = random.Random(18)


def nli(l, most):
    seen = set()
    out = []
    for line in open(f"{TEXTS}/en-{l}.tsv", encoding="utf8"):
        p = line.rstrip("\n").split("\t")
        if len(p) < 4:
            continue
        for a, b in ((p[0], p[2]), (p[1], p[3])):
            a, b = en(a), fo(b)
            n, m = len(a.split()), len(b.split())
            if not (3 <= n <= 15 and 2 <= m <= 18) or a in seen or LAT.search(b) or not RTL.search(b) or RTL.search(a):
                continue
            seen.add(a)
            out.append((a, b))
    rng.shuffle(out)
    return out[:most]


def load(l):
    return {r["id"]: r for r in map(json.loads, open(f"{MASSIVE}/{l}.jsonl", encoding="utf8"))}


E = load("en-US")


def massive(l):
    out = []
    for i, r in load(l).items():
        if i in E and r["partition"] == "train" and not LAT.search(r["utt"]) and len(r["utt"].split()) >= 2:
            out.append((E[i]["utt"].strip(), fo(r["utt"])))
    return out


for l, m, n in (("ar", "ar-SA", 220000), ("ur", "ur-PK", 120000), ("he", "he-IL", 0), ("fa", "fa-IR", 0)):
    a = nli(l, n) if n else []
    b = massive(m)
    with open(f"{TEXTS}/pairs.{l}.tsv", "w", encoding="utf8") as f:
        for k, (x, y) in enumerate(a):
            f.write(f"n{k}\t{x}\t{y}\n")
        for k, (x, y) in enumerate(b):
            f.write(f"m{k}\t{x}\t{y}\n")
    print(l, len(a), len(b))
