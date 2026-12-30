"""Random search over keys.py (M5b-layouts §4.3 of 92972563 with spec §6.3 rules 1, 5(f), 6(c)).

    python keys_explore.py [seconds [seed [lists]]]
        lists: full (every list names both devices of its target) or part (offers and promotions
        name only the first device half of the time; the rest follows from the target's Devices)

Histories: draft2_hands' backbones (1 to 9 changes of hands, too-late acts by the owner's other
device, and in half of them 3 to 8 operations by anybody, dated back), given keys: every device
signs with its own; each Add carries a join key and is followed by the newcomer's first Devices,
signed with it, listing both devices; O1 lists O2 at once; promotions and offers list the target's
keys.

Checks:
- same: with every key true, the state is the one of draft2.py on the same graph (keys change
  nothing for honest people). With "part" lists as well. Honest backbones only: in the mixed
  ones, an operation dated back to before its author was added has a key nobody listed.
- arrival: another arrival order with the same owners gives the same state and the same keys in S,
  with sessions to everybody and without.
- cheat: somebody with no rights today (out, or an owner of before who is no admin now) writes 1 to
  4 operations in others' names with its own key, dated back, got last: forged Devices (with the
  join keys of those it added), offers and Accepts with lists of its own keys, promotions,
  removals, a Leave. With sessions to everybody and without: does the state change?
"""
from __future__ import annotations

import random
import sys
import time

import draft2 as D2
import draft2_hands as H
import keys as K
from draft2 import TEXT
from draft2_cases import describe
from model import Log, mk


def T(d):
    return f"k:{d}"


def two(x):
    return (f"{x}1", f"{x}2")


def keyed(ops, rng, part):
    """The same history with keys. Returns (ops, who added whom: {adder: [accounts]})."""
    L = Log(ops)
    out, mapped = [], {}
    added = {}
    n = 0
    for h in L.order:
        o = L.ops[h]
        args = dict(o.args)
        preds = [mapped[p] for p in o.preds]
        if o.kind == "Add":
            n += 1
            args["join"] = f"j:{args['member']}:{n}"
            added.setdefault(o.author, []).append(args["member"])
        if o.kind == "SetRole" and args.get("role") == "admin" or o.kind == "TransferOwner":
            x = args.get("member") or args.get("to")
            devs = two(x)[:1] if part and rng.random() < 0.5 else two(x)
            args["keys"] = tuple((d, T(d)) for d in devs)
        o2 = mk(o.author, o.device, o.kind, preds, nonce=o.nonce, key=T(o.device),
                **{k: v for k, v in args.items() if k != "transfer"},
                **({"transfer": mapped[args["transfer"]]} if "transfer" in args else {}))
        out.append(o2)
        mapped[h] = o2.h
        tip = o2
        if o.kind == "Create":
            tip = mk(o.author, f"{o.author}1", "Devices", [o2], key=T(f"{o.author}1"),
                     keys=tuple((d, T(d)) for d in two(o.author)), revoke=None, join=None)
            out.append(tip)
        elif o.kind == "Add":
            x = args["member"]
            tip = mk(x, f"{x}1", "Devices", [o2], nonce=n, key=T(f"{x}1"),
                     keys=tuple((d, T(d)) for d in two(x)), revoke=None, join=args["join"])
            out.append(tip)
        if tip is not o2:
            mapped[h] = tip.h                      # what came after has seen the Devices too
            # but an Accept names its offer, and a Devices' own author is the newcomer
    return out, added


def sessions_all(ops):
    acc = {o.author for o in ops}
    return {(x, d): T(d) for x in acc for d in two(x)}


def cheat_ops(rng, ops, g, F, added):
    L = g.log
    cands = [x for x in H.PEOPLE if x != F.owner and (x not in F.roles or
             (x in g.owners[:-1] and F.roles.get(x) != "admin"))]
    cands = [x for x in cands if any(o.author == x for o in ops)]
    if not cands:
        return None
    c = rng.choice(cands)
    key = T(f"{c}1")
    pool = list(ops)
    new = []
    for i in range(rng.randint(1, 4)):
        pre = [rng.choice(pool[:max(2, len(pool) * 2 // 3)]).h]
        if new and rng.random() < 0.5:
            pre = [new[-1].h]
        y = rng.choice([p for p in H.PEOPLE if p != c])
        z = rng.choice([p for p in H.PEOPLE if p != y])
        n = 9000 + i
        k = rng.choice(["Devices", "Devices", "Offer", "Accept", "Promote", "Remove", "Leave", "Add"])
        if k == "Devices":
            mine = added.get(c, [])
            if mine and rng.random() < 0.7:
                y = rng.choice(mine)
                joins = [o.arg("join") for o in ops if o.kind == "Add" and o.arg("member") == y]
                j = rng.choice(joins)
            else:
                j = None
            o = mk(y, f"{y}1", "Devices", pre, nonce=n, key=key,
                   keys=((f"{y}1", key), (f"{y}9", key)), revoke=rng.choice([None, f"{y}2"]), join=j)
        elif k == "Offer":
            o = mk(y, f"{y}1", "TransferOwner", pre, nonce=n, key=key, to=z,
                   keys=((f"{z}1", key),))
        elif k == "Accept":
            offers = [q for q in pool if q.kind == "TransferOwner"]
            t = rng.choice(offers)
            to = t.arg("to")
            if to == c:
                continue                           # its own Accept of an open offer may count
            o = mk(to, f"{to}1", "Accept", list({t.h} | set(pre)), nonce=n, key=key, transfer=t.h)
        elif k == "Promote":
            o = mk(y, f"{y}1", "SetRole", pre, nonce=n, key=key, member=z, role="admin",
                   keys=((f"{z}1", key),))
        elif k == "Leave":
            o = mk(y, f"{y}1", "Leave", pre, nonce=n, key=key)
        elif k == "Add":
            o = mk(y, f"{y}1", "Add", pre, nonce=n, key=key, member=c if c != y else z, join=f"j:c{n}")
        else:
            o = mk(y, f"{y}1", "Remove", pre, nonce=n, key=key, member=z)
        if any(p not in {q.h for q in pool} for p in o.preds):
            continue
        new.append(o)
        pool.append(o)
    return c, new


KCFG = K.KTEXT


def solve(ops, arrival=None, sessions=None):
    """The state by the walk, checked against every equation; None if that fails."""
    g = K.KeyGroup(ops, TEXT, arrival, sessions=sessions, kcfg=KCFG)
    sol, ok = g.walk()
    if not ok:
        return None, g
    return g.final(sol), g


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    part = (sys.argv[3] if len(sys.argv) > 3 else "full") == "part"
    global KCFG
    for kv in sys.argv[4:]:                       # readings, e.g. devices=seen
        k, v = kv.split("=")
        KCFG = K.replace(KCFG, **{k: v})
    rng = random.Random(seed)
    t0 = time.time()
    stats = {}
    shown = {}

    def bump(k):
        stats[k] = stats.get(k, 0) + 1

    def show(kind, ops, note):
        shown[kind] = shown.get(kind, 0) + 1
        if shown[kind] <= 1:
            print(f"\n--- {kind}: {note}\n{Log(ops).show()}")

    while time.time() - t0 < secs:
        hands = rng.randint(1, 9)
        mixed = rng.random() < 0.5
        raw = H.mixed(rng, hands) if mixed else H.honest(rng, hands)[0]
        ops, added = keyed(raw, rng, part)
        bump("histories, mixed" if mixed else "histories, honest")
        arr = [o.h for o in ops]
        F, g = solve(ops, arr)
        if F is None:
            bump("walk not a solution")
            show("walk not a solution", ops, "")
            continue
        # same: draft2 on the same graph
        g0 = D2.Group(ops, TEXT, arr)
        s0, ok0 = g0.walk()
        if not mixed and ok0 and g0.final(s0).key() != F.key():
            bump("keys change an honest state")
            show("keys change an honest state", ops, f"{describe(g0.final(s0))} -> {describe(F)}")
        free = sum(1 for o in ops if o.kind not in D2.RULE2)
        if free <= 14:
            bump("full solver run")
            sts = g.run()
            if len(sts) != 1:
                bump(f"{len(sts)} solutions")
                show("not one solution", ops, "")
        # arrival
        ses = sessions_all(ops)
        Fs, gs = solve(ops, arr, ses)
        arr2 = H.random_extension(rng, Log(ops))
        for name, sess, base, gb in (("no sessions", None, F, g), ("sessions", ses, Fs, gs)):
            if base is None:
                continue
            F2, g2 = solve(ops, arr2, sess)
            if F2 is None:
                bump(f"arrival ({name}): walk not a solution")
                continue
            if g2.owners != gb.owners:
                continue
            bump(f"arrival tried ({name})")
            if g2.full_key(F2) != gb.full_key(base):
                bump(f"ARRIVAL CHANGED ({name})")
                show(f"arrival changed ({name})", ops, f"{gb.full_key(base)} -> {g2.full_key(F2)}")
        # cheat
        lo = cheat_ops(rng, ops, g, F, added)
        if lo:
            c, new = lo
            if not new:
                continue
            arrc = arr + [o.h for o in new]
            for name, sess, base, gb in (("no sessions", None, F, g), ("sessions", ses, Fs, gs)):
                if base is None:
                    continue
                F3, g3 = solve(ops + new, arrc, sess)
                bump(f"cheat tried ({name})")
                if F3 is None:
                    bump(f"cheat ({name}): walk not a solution")
                    show(f"cheat walk ({name})", ops + new, "")
                    continue
                if F3.key() != base.key():
                    bump(f"CHEAT CHANGED THE STATE ({name})")
                    show(f"cheat changed ({name})", ops + new,
                         f"cheat {c}: {describe(base)} -> {describe(F3)}")
    print(f"\nseed {seed}, lists {'part' if part else 'full'}, {KCFG}, {time.time() - t0:.0f} s")
    for k in sorted(stats):
        print(f"  {k:44} {stats[k]}")


if __name__ == "__main__":
    main()
