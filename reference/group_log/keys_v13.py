"""V13 (orch, 2026-12-31) = V12_ON + (v') (a Leave's key counts also by the list of a standing
SetRole of LEVEL 1 of its author beside it) + 5(b)'s revocation that hasn't seen the Leave.

    python keys_v13.py newcomer SECONDS [seed [honest|beside]]
        keys_circle's small histories, but promotions are by O or, half the time, by somebody
        promoted before: one state under each reading, and how often somebody who left (no Add or
        promotion of theirs has seen their Leave) is in the end state
    python keys_v13.py admincheat N [seed] [part]
        orch's second break: an admin Q dates a promotion of X back, with a key of Q's own for X1,
        and writes a Leave as X1 with that key: is X out (and not without the Leave)?
"""
from __future__ import annotations

import random
import sys
import time

import draft2 as D2
import draft2_hands as H
import keys as K
import keys_explore as E
from draft2 import TEXT
from draft2_cases import describe
from model import Log, mk

READ = {"V11": K.V11, "V12_ON": K.V12_ON, "V12_V": K.V12_V, "V13": K.V13}
NEW = ["B", "C", "D", "E", "F"]
MOTIF = 0.4


def T(d):
    return f"k:{d}"


def two(x):
    return ((f"{x}1", T(f"{x}1")), (f"{x}2", T(f"{x}2")))


def history(rng, honest, by_admins=0.5):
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
    admins = []

    def giver():
        if admins and rng.random() < by_admins:
            g = rng.choice(admins)
            return g, f"{g}1"
        return "O", "O1"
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
            gv, gd = giver()
            p = mk(gv, gd, "SetRole", [d.h], nonce=n, key=T(gd), member=x, role="admin", keys=two(x))
            admins.append(x)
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
            gv, gd = giver()
            if gv != x:
                ops.append(mk(gv, gd, "SetRole", pre, nonce=n, key=T(gd), member=x, role="admin", keys=two(x)))
                admins.append(x)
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



def left_but_in(ops, S):
    """Accounts with a Leave that no Add or promotion of theirs has seen, by a device that nothing
    revokes, and in S."""
    L = Log(ops)
    out = []
    for h in L.order:
        o = L.ops[h]
        if o.kind != "Leave" or o.author not in S.roles:
            continue
        if any(L.ops[r].kind == "Devices" and L.ops[r].author == o.author and L.ops[r].arg("revoke") == o.device
               for r in L.order):
            continue                       # a revoked device's Leave is not somebody who wants out
        if not any(L.ops[d].kind == "Devices" and L.ops[d].author == o.author and L.ops[d].arg("join")
                   for d in L.order):
            continue                       # no first Devices: an honest app always writes one
        if not any(L.ops[q].kind == "Add" and L.ops[q].arg("member") == o.author for q in L.anc[h]):
            continue                       # before its own Add: no honest app writes that
        back = any(L.ops[q].kind in ("Add", "SetRole") and L.ops[q].arg("member") == o.author
                   and L.ops[q].arg("role") != "member" and h in L.anc[q] for q in L.order)
        if not back:
            out.append(o.author)
    return sorted(set(out))


def newcomer(secs, seed, mode):
    rng = random.Random(seed)
    t0 = time.time()
    n, multi, stay, shown = 0, {r: 0 for r in READ}, {r: 0 for r in READ}, set()
    while time.time() - t0 < secs:
        ops = history(rng, mode)
        if sum(1 for o in ops if o.kind not in D2.RULE2) > 18:
            continue
        n += 1
        arr = [o.h for o in ops]
        for r, kc in READ.items():
            st = K.KeyGroup(ops, TEXT, arr, limit=8, kcfg=kc).run()
            if len(st) != 1:
                multi[r] += 1
                if (r, "m") not in shown:
                    shown.add((r, "m"))
                    print(f"--- {r}: {len(st)} states\n{Log(ops).show()}")
                continue
            lb = left_but_in(ops, st[0][0])
            if lb:
                stay[r] += 1
                if r == "V13" and r not in shown:
                    shown.add(r)
                    print(f"--- V13: left, but in: {lb}: {describe(st[0][0])}\n{Log(ops).show()}")
    print(f"newcomer, {mode or 'dated back and beside'}, seed {seed}, {n} histories, {time.time() - t0:.0f} s")
    print(f"  not one state: {multi}")
    print(f"  somebody who left is in: {stay}")


def admincheat(n, seed):
    rng = random.Random(seed)
    tried, out = 0, {r: 0 for r in READ}
    shown = set()
    while tried < n:
        raw = H.honest(rng, rng.randint(1, 9))[0]
        ops, added = E.keyed(raw, rng, "part" in sys.argv)
        arr = [o.h for o in ops]
        F, g = E.solve(ops, arr)
        if F is None:
            continue
        adm = [x for x, r in F.roles.items() if r == "admin" and x != F.owner]
        tgt = [x for x in F.roles if x != F.owner]
        if not adm or len(tgt) < 2:
            continue
        q = rng.choice(adm)
        x = rng.choice([y for y in tgt if y != q])
        L = Log(ops)
        early = [h for h in L.order if L.ops[h].kind not in ("Create",)]
        p = mk(q, f"{q}1", "SetRole", [rng.choice(early)], nonce=9001, key=T(f"{q}1"), member=x, role="admin",
               keys=((f"{x}1", T(f"{q}1")),))
        heads = [h for h in L.order if not any(h in L.ops[o].preds for o in L.order)]
        lv = mk(x, f"{x}1", "Leave", [rng.choice(heads)], nonce=9002, key=T(f"{q}1"))
        if p.h in Log(ops + [p, lv]).anc[lv.h]:
            continue
        tried += 1
        for r, kc in READ.items():
            arr2 = arr + [p.h, lv.h]
            g1 = K.KeyGroup(ops + [p, lv], TEXT, arr2, kcfg=kc)
            s1, ok1 = g1.walk()
            g2 = K.KeyGroup(ops + [p, lv], TEXT, arr2, kcfg=kc, inert=frozenset([lv.h]))
            s2, ok2 = g2.walk()
            if not (ok1 and ok2):
                continue
            F1, F2 = g1.final(s1), g2.final(s2)
            if x in F2.roles and x not in F1.roles:
                out[r] += 1
                if r not in shown:
                    shown.add(r)
                    print(f"--- {r}: admin {q} throws {x} out: {describe(F2)} -> {describe(F1)}")
    print(f"admin cheat, {n} tries, seed {seed}: the target thrown out by the forged Leave: {out}")


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "newcomer":
        newcomer(float(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 1,
                 sys.argv[4] if len(sys.argv) > 4 else "")
    else:
        admincheat(int(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 and sys.argv[3].isdigit() else 1)
