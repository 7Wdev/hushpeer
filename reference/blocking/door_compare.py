"""door.py (mine, from the text) against rule.py (docs/reports/blocking-models/ on claude/m5c
814ce468), over the same histories.

    python door_compare.py <path of rule.py> [histories [seed]]

Histories are made the way rule.py makes its vectors (accounts that come once or twice by one of
its keys, blocks, words, undos, Open now). They are translated to my ops:
    ("in", t, a, k)   -> came(a, k); ("friend", n) is my ("intro", n)
    ("block", t, a)   -> block(a, person a)
    ("word", t, a)    -> block(a) and word(a) at t (rule.py takes a word without a block as both)
    ("undo", t, a)    -> unblock(person a): its blocks and words before t go
    ("open", t, None) -> open_now; ("open", t, ("group", n)) -> let_members(n)
Both are asked at moments in the history, rule.py with the ops up to that moment. Answers:
mine "in" and "trickle" are its "i", "wait" its "w", "new key" and an introduction that doesn't
count ("plain") its "n".

First under my readings; then under the readings that rule.py takes; then from those, one of
mine at a time, to show what each difference does, with its shortest history.
"""
from __future__ import annotations

import importlib.util
import random
import sys
from dataclasses import replace

import door as D

ALIGNED = replace(D.TEXT, came="public_before", door_scope="used", came_tie="ge", shift="before",
                  trickle=False, open_tie="later_time", intro_count="came_after_word")
MINE_BACK = {
    "came (mine: any arrival, last)": dict(came="last"),
    "door_scope (mine: the person's copies)": dict(door_scope="person"),
    "came_tie (mine: strictly after)": dict(came_tie="strict"),
    "shift (mine: halve after the table)": dict(shift="after"),
    "trickle (mine: the door remembers)": dict(trickle=True),
    "open_tie (mine: by op order)": dict(open_tie="position"),
    "intro_count (mine: another person's earlier word)": dict(intro_count="person"),
}


def load(path):
    spec = importlib.util.spec_from_file_location("rule_theirs", path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def their_history(R, rng):
    """As rule.py's vectors(), with its keys."""
    ops, span = [], rng.choice((1, 20, 90, 500))
    for a in range(1, rng.randrange(2, 10)):
        t = span * rng.random()
        for _ in range(rng.choice((1, 1, 1, 2))):
            ops.append(("in", R.ms(t + rng.choice((0, 0, 3)) * rng.random()), a,
                        rng.choice(R.KEYS + R.KEYS[1:3] * 2)))
        for _ in range(rng.choice((0, 1, 1, 1, 2))):
            ops.append((rng.choice(("block", "word", "word")), R.ms(t + rng.choice((.002, 1, 30)) * rng.random()), a))
        if rng.random() < .1:
            ops.append(("undo", R.ms(t + 9 * rng.random()), a))
    for _ in range(rng.choice((0, 0, 0, 1, 2))):
        ops.append(("open", R.ms(span * rng.random()), rng.choice((None, None, ("group", 1)))))
    nows = sorted({R.ms(span * 1.3 * rng.random()) for _ in range(8)} | {o[1] for o in ops} | {o[1] + 1 for o in ops})
    return ops, nows


def key_mine(k):
    return ("intro", f"F{k[1]}") if k[0] == "friend" else k


def to_mine(ops):
    out, n = [], 0

    def add(*o):
        nonlocal n
        n += 1
        out.append((o[0], n) + o[1:])

    for o in sorted(ops, key=lambda o: (o[1], ("in", "block", "word", "undo", "open").index(o[0]))):
        kind, t = o[0], o[1]
        if kind == "in":
            add(t, "came", o[2], key_mine(o[3]))
        elif kind == "block":
            add(t, "block", o[2], f"P{o[2]}")
        elif kind == "word":
            add(t, "block", o[2], f"P{o[2]}")
            add(t, "word", o[2])
        elif kind == "undo":
            add(t, "unblock", f"P{o[2]}")
        elif kind == "open":
            if o[2] is None:
                add(t, "open_now")
            else:
                add(t, "let_members", o[2][1])
    return out


def mine_letter(a):
    return {"in": "i", "trickle": "i", "wait": "w", "new key": "n", "plain": "n"}[a[0]]


def theirs_at(R, ops, now, keys):
    sub = [o for o in ops if o[1] <= now]
    s = R.work_out(sub)
    return "".join(R.answer(s, k, now)[0] for k in keys)


def mine_at(ops_m, now, keys, cfg):
    a = D.answer(ops_m, now, cfg)
    return "".join(mine_letter(a.get(key_mine(k), ("in",))) for k in keys)


def run(R, hists, cfg):
    diffs = []
    keys = R.KEYS
    for ops, nows in hists:
        ops_m = to_mine(ops)
        for now in nows:
            a, b = mine_at(ops_m, now, keys, cfg), theirs_at(R, ops, now, keys)
            if a != b:
                diffs.append((len(ops), ops, now, a, b))
                break
    diffs.sort(key=lambda d: d[0])
    return diffs


def show(R, d):
    n, ops, now, a, b = d
    names = " ".join("%s:%d" % k for k in R.KEYS)
    lines = [f"    at {now} ms ({names}): mine {a}, rule.py {b}"]
    for o in sorted(ops, key=lambda o: o[1]):
        lines.append("      " + " ".join(str(x) for x in o))
    return "\n".join(lines)


def main():
    R = load(sys.argv[1])
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 2000
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 20261230
    rng = random.Random(seed)
    hists = [their_history(R, rng) for _ in range(count)]
    print(f"{count} histories (seed {seed}), each asked at {sum(len(n) for _, n in hists) // count} moments on average")
    for name, cfg in (("my readings", D.TEXT), ("rule.py's readings", ALIGNED)):
        d = run(R, hists, cfg)
        print(f"\n{name}: {len(d)} histories differ")
        if d:
            print(show(R, d[0]))
    for name, back in MINE_BACK.items():
        d = run(R, hists, replace(ALIGNED, **back))
        print(f"\nrule.py's readings but {name}: {len(d)} differ")
        if d:
            print(show(R, d[0]))


if __name__ == "__main__":
    main()
