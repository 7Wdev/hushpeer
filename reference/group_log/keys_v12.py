"""V12 of the key rule (orch, 2026-12-31) against V11, on the same histories.

    python keys_v12.py thief N [seed]     the stolen phone of keys_explore.py
    python keys_v12.py cheat N [seed]     the cheats of keys_explore.py, outside and inside
    python keys_v12.py honest N [seed]    honest histories: does V12, off or on, change a state?

Each history and its forged operations are drawn once (under V11) and then judged under V11, V12
and V12 with (iv). A "change" is what keys_explore counts: the thief's operations change the state,
or the cheat's forgeries do (against the same with them inert). Reported: how many changes under
each reading, and the histories that change under V12 (off or on) but not under V11, with one shown.
"""
from __future__ import annotations

import random
import sys

import draft2_hands as H
import keys as K
import keys_explore as E
from draft2 import TEXT
from draft2_cases import describe
from model import Log

READ = {"V11": K.V11, "V12": K.V12, "V12on": K.V12_ON}
if "v" in sys.argv:                    # (iv) on and my (v) in place of V12 off
    READ["V12"] = K.V12_V
if "13" in sys.argv:                   # V13 in place of V12 off
    READ["V12"] = K.V13
if "bare" in sys.argv:                 # V11 without its third sentence and without (i): what (i) is for
    READ["V12on"] = K.replace(K.V11, against_effect=False)


def solve(ops, arr, sess, kc, inert=frozenset()):
    g = K.KeyGroup(ops, TEXT, arr, sessions=sess, kcfg=kc, inert=inert)
    sol, ok = g.walk()
    return (g.final(sol) if ok else None), g


def thief(n, seed):
    rng = random.Random(seed)
    cnt = {r: 0 for r in READ}
    cnt_np = {r: 0 for r in READ}
    new_in = {"V12": [], "V12on": []}
    fixed = {"V12": 0, "V12on": 0}
    done = 0
    while done < n:
        hands = rng.randint(1, 9)
        mixed = rng.random() < 0.5
        raw = H.mixed(rng, hands) if mixed else H.honest(rng, hands)[0]
        ops, added = E.keyed(raw, rng, "part" in sys.argv)
        F, g = solve(ops, [o.h for o in ops], None, K.V11)
        if F is None:
            continue
        V, honest, new, kinds = E.thief_ops(rng, ops, F)
        if not new:
            continue
        done += 1
        base_ops = ops + honest
        arr = [o.h for o in base_ops]
        ses = E.sessions_all(base_ops)
        ses[(V, f"{V}3")] = E.T(f"{V}3")
        pp = any(k.startswith(("Offer", "Revoke")) for k in kinds)
        ch = {}
        for r, kc in READ.items():
            c = False
            for place in ("first", "last"):
                arrc = E.place_first(arr, base_ops, new) if place == "first" else arr + [o.h for o in new]
                for sess in (None, ses):
                    F0, _ = solve(base_ops, arr, sess, kc)
                    F1, _ = solve(base_ops + new, arrc, sess, kc)
                    if F0 is None or F1 is None or F0.key() != F1.key():
                        c = True
            ch[r] = c
            cnt[r] += c
            cnt_np[r] += c and not pp
        for r in ("V12", "V12on"):
            if ch[r] and not ch["V11"]:
                new_in[r].append((base_ops + new, V, sorted(kinds)))
            if ch["V11"] and not ch[r]:
                fixed[r] += 1
    print(f"thief, {n} histories, seed {seed}: changed (or no solution) V11 {cnt['V11']}, V12 {cnt['V12']}, "
          f"V12 on {cnt['V12on']}; without the passphrase (no offer, no revocation): {cnt_np}")
    for r in ("V12", "V12on"):
        print(f"  {r}: changed where V11 didn't: {len(new_in[r])}; V11 changed and {r} not: {fixed[r]}")
        if new_in[r]:
            ops, V, kinds = new_in[r][0]
            print(f"  first, V={V}, {kinds}:\n{Log(ops).show()}")


def cheat(n, seed):
    rng = random.Random(seed)
    cnt = {r: 0 for r in READ}
    new_in = {"V12": [], "V12on": []}
    fixed = {"V12": 0, "V12on": 0}
    done = 0
    while done < n:
        hands = rng.randint(1, 9)
        mixed = rng.random() < 0.5
        raw = H.mixed(rng, hands) if mixed else H.honest(rng, hands)[0]
        ops, added = E.keyed(raw, rng, "part" in sys.argv)
        arr = [o.h for o in ops]
        F, g = solve(ops, arr, None, K.V11)
        if F is None:
            continue
        ses = E.sessions_all(ops)
        for inside in (False, True):
            lo = E.cheat_ops(rng, ops, g, F, {k: list(v) for k, v in added.items()}, inside)
            if not lo or not lo[1]:
                continue
            c, new = lo
            done += 1
            own, liar = E.allowed(new, c)
            keep = set(o.h for o in own + liar)
            forged = frozenset(o.h for o in new if o.h not in keep)
            ch = {}
            for r, kc in READ.items():
                x = False
                for sess in (None, ses):
                    arrc = arr + [o.h for o in new]
                    F3, _ = solve(ops + new, arrc, sess, kc)
                    F4, _ = solve(ops + new, arrc, sess, kc, inert=forged)
                    if F3 is None or F4 is None or F3.key() != F4.key():
                        x = True
                ch[r] = x
                cnt[r] += x
            for r in ("V12", "V12on"):
                if ch[r] and not ch["V11"]:
                    new_in[r].append((ops + new, c, inside))
                if ch["V11"] and not ch[r]:
                    fixed[r] += 1
    print(f"cheats, {n} forged sets, seed {seed}: forgeries changed (or no solution) {cnt}")
    for r in ("V12", "V12on"):
        print(f"  {r}: changed where V11 didn't: {len(new_in[r])}; V11 changed and {r} not: {fixed[r]}")
        if new_in[r]:
            ops, c, inside = new_in[r][0]
            print(f"  first, cheat {c} ({'inside' if inside else 'outside'}):\n{Log(ops).show()}")


def honest(n, seed):
    rng = random.Random(seed)
    diff = {"V12": 0, "V12on": 0}
    nosol = {r: 0 for r in READ}
    shown = set()
    for _ in range(n):
        hands = rng.randint(1, 9)
        raw = H.honest(rng, hands)[0]
        ops, added = E.keyed(raw, rng, "part" in sys.argv)
        arr = [o.h for o in ops]
        st = {}
        for r, kc in READ.items():
            F, _ = solve(ops, arr, None, kc)
            st[r] = F
            nosol[r] += F is None
        for r in ("V12", "V12on"):
            if st[r] is not None and st["V11"] is not None and st[r].key() != st["V11"].key():
                diff[r] += 1
                if r not in shown:
                    shown.add(r)
                    print(f"  {r} differs: {describe(st['V11'])} -> {describe(st[r])}\n{Log(ops).show()}")
    print(f"honest, {n} histories, seed {seed}: states that differ from V11 {diff}; walk not a solution {nosol}")


if __name__ == "__main__":
    what, n = sys.argv[1], int(sys.argv[2])
    seed = int(sys.argv[3]) if len(sys.argv) > 3 and sys.argv[3].isdigit() else 1
    {"thief": thief, "cheat": cheat, "honest": honest}[what](n, seed)
