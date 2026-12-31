"""The circle of members' Adds (the log helper, tenth draft 9a6633dc) and its cure, narrow (the
tenth draft's) or wide (orch's), with keys.py's V10 (the ninth draft's sentences on).

    python keys_circle.py [seconds [seed [honest]]]

Small histories in which members may add: O founds the group and adds M, N and P with join keys;
then 5 to 9 operations, each with parents from anywhere (dated back, beside) or after the last:
a member's or admin's Add of a newcomer with a join key of its own (and mostly the newcomer's
first Devices with it), a Leave, a promotion by O with the target's keys, a Remove by anybody, a
revocation of one's first device by one's second, a demotion by O. With "honest", each operation
comes after everything before it (nothing beside, nothing dated back); with "beside", after one of
the last three (honest apps that haven't heard of each other), and the circle's half without the
newcomer's act after its own Leave.

Per history and reading (none, narrow, wide), the full solver: how many solutions agree with
themselves, and how many end states. Then the end states of the three readings are compared.
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import draft2 as D2
import keys as K
from draft2 import TEXT
from draft2_cases import describe
from model import Log, mk

READ = {"none": K.V10, "narrow": replace(K.V10, l3="narrow"), "wide": replace(K.V10, l3="wide"),
        "V11": K.V11, "V12": K.V12, "V12on": K.V12_ON, "V12v": K.V12_V, "V13": K.V13}
if "--v12" in sys.argv:                       # V11 against V12, off and on, only
    sys.argv.remove("--v12")
    READ = {k: READ[k] for k in ("V11", "V12on", "V12v", "V13")}
NEW = ["B", "C", "D", "E", "F"]
MOTIF = 0.4


def T(d):
    return f"k:{d}"


def two(x):
    return ((f"{x}1", T(f"{x}1")), (f"{x}2", T(f"{x}2")))


def history(rng, honest):
    c = mk("O", "O1", "Create", key=T("O1"), name="g")
    ops = [c]
    last = mk("O", "O1", "Devices", [c], key=T("O1"), keys=two("O"), revoke=None, join=None)
    ops.append(last)
    last = mk("O", "O1", "SetPolicy", [last], key=T("O1"), add_members="all")
    ops.append(last)
    for x in ("M", "N", "P"):
        a = mk("O", "O1", "Add", [last], key=T("O1"), member=x, join=f"j:{x}")
        d = mk(x, f"{x}1", "Devices", [a], key=T(f"{x}1"), keys=two(x), revoke=None, join=f"j:{x}")
        ops += [a, d]
        last = d
    added = ["M", "N", "P"]
    fresh = list(NEW)
    n = 0
    for _ in range(rng.randint(5, 9)):
        n += 1
        if honest == "honest":
            L = Log(ops)
            heads = [h for h in L.order if not any(h in L.ops[q].preds for q in L.order)]
            pre = heads
        elif honest == "beside":
            pre = [rng.choice(ops[-3:]).h]             # beside recent ones, never dated back far
        else:
            pre = list({rng.choice(ops[2:9] if rng.random() < 0.5 else ops[2:]).h
                        for _ in range(rng.choice([1, 1, 2]))})
            L = Log(ops)
            pre = [h for h in pre if not any(h in L.anc[q] for q in pre if q != h)]
        r = rng.random()
        if honest != "honest" and r < MOTIF and fresh:
            # the circle's half: a member's newcomer, its Devices, its Leave, O's promotion beside
            # it, and an act by the newcomer that has seen both
            who = rng.choice(added)
            x = fresh.pop(0)
            j = f"j:{x}:{n}"
            a = mk(who, f"{who}1", "Add", pre, nonce=n, key=T(f"{x}1") if False else T(f"{who}1"), member=x, join=j)
            d = mk(x, f"{x}1", "Devices", [a.h], nonce=n, key=T(f"{x}1"), keys=two(x), revoke=None, join=j)
            lv = mk(x, f"{x}1", "Leave", [d.h], nonce=n, key=T(f"{x}1"))
            p = mk("O", "O1", "SetRole", [d.h], nonce=n, key=T("O1"), member=x, role="admin", keys=two(x))
            v = rng.choice([y for y in added if y != x])
            act = rng.choice(["Remove", "Remove", "Mute", "Add"])
            if act == "Add" and fresh:
                y = fresh.pop(0)
                e = mk(x, f"{x}1", "Add", [lv.h, p.h], nonce=n, key=T(f"{x}1"), member=y, join=f"j:{y}:{n}")
                added.append(y)
            else:
                e = mk(x, f"{x}1", "Remove" if act != "Mute" else "Mute", [lv.h, p.h], nonce=n, key=T(f"{x}1"), member=v)
            ops += [a, d, lv, p] + ([] if honest == "beside" else [e])
            added.append(x)
            continue
        if r < 0.3 and fresh:
            who = rng.choice(added)
            x = fresh.pop(0)
            j = f"j:{x}:{n}"
            a = mk(who, f"{who}1", "Add", pre, nonce=n, key=T(f"{who}1"), member=x, join=j)
            ops.append(a)
            if rng.random() < 0.85:
                ops.append(mk(x, f"{x}1", "Devices", [a.h], nonce=n, key=T(f"{x}1"), keys=two(x), revoke=None, join=j))
            added.append(x)
        elif r < 0.5:
            x = rng.choice(added)
            ops.append(mk(x, f"{x}1", "Leave", pre, nonce=n, key=T(f"{x}1")))
        elif r < 0.65:
            x = rng.choice(added)
            ops.append(mk("O", "O1", "SetRole", pre, nonce=n, key=T("O1"), member=x, role="admin", keys=two(x)))
        elif r < 0.85:
            who = rng.choice(added + ["O"])
            x = rng.choice([y for y in added if y != who])
            ops.append(mk(who, f"{who}1", "Remove", pre, nonce=n, key=T(f"{who}1"), member=x))
        elif r < 0.93:
            x = rng.choice(added)
            ops.append(mk(x, f"{x}2", "Devices", pre, nonce=n, key=T(f"{x}2"), keys=(), revoke=f"{x}1", join=None))
        else:
            x = rng.choice(added)
            ops.append(mk("O", "O1", "SetRole", pre, nonce=n, key=T("O1"), member=x, role="member", keys=two(x)))
    return ops


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    honest = sys.argv[3] if len(sys.argv) > 3 else ""
    rng = random.Random(seed)
    t0 = time.time()
    stats = {}
    shown = {}

    def bump(k):
        stats[k] = stats.get(k, 0) + 1

    def show(kind, ops, note):
        shown[kind] = shown.get(kind, 0) + 1
        if shown[kind] <= 2:
            print(f"\n--- {kind}: {note}\n{Log(ops).show()}")

    while time.time() - t0 < secs:
        ops = history(rng, honest)
        free = sum(1 for o in ops if o.kind not in D2.RULE2)
        if free > 18:
            continue
        bump("histories")
        arr = [o.h for o in ops]
        got = {}
        for name, kc in READ.items():
            g = K.KeyGroup(ops, TEXT, arr, limit=8, kcfg=kc)
            states = g.run()
            got[name] = states
            if len(states) != 1:
                bump(f"{name}: {len(states)} states")
                show(f"{name}: {len(states)} states", ops, " | ".join(describe(S) for S, _ in states))
        for a, b in (("none", "narrow"), ("narrow", "wide"), ("none", "wide"), ("V11", "V12"), ("V12", "V12on"), ("V12on", "V12v"), ("V11", "V12v"), ("V12on", "V13"), ("V12v", "V13")):
            if a not in got or b not in got:
                continue
            if len(got[a]) == 1 and len(got[b]) == 1 and got[a][0][0].key() != got[b][0][0].key():
                bump(f"{a} and {b} differ")
                show(f"{a} and {b} differ", ops, f"{describe(got[a][0][0])}  ->  {describe(got[b][0][0])}")
    print(f"\nseed {seed}, {honest or 'dated back and beside'}, {time.time() - t0:.0f} s")
    for k in sorted(stats):
        print(f"  {k:40} {stats[k]}")


if __name__ == "__main__":
    main()
