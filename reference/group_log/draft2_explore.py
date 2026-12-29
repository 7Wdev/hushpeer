"""Random search over the second draft's §6.3 (draft2.py).

    python draft2_explore.py [seconds [seed [checks [p_offer/p_accept]]]]
        checks: a comma list of: unique, walk, late, void, readings, arrival (default: all)

Histories: 6 accounts, O, A and D with 2 devices; a short honest start (adds, a promotion,
sometimes members may add); then 7 to 10 random operations with parents from anywhere in the
log (dated back) or after the device's own last one. Transfers are frequent: a third of the
operations are offers or Accepts, most offers by the owner of the last reign, Accepts of any
offer that names the author, many left open, so 3 and more reigns occur.

Per history:
- unique: the equations have exactly one end state, for the arrival order of the log.
- walk: the order of work finds a solution, and it is that one.
- late: somebody whom an owner removed (or an owner of before, or a departed admin) writes 1 to 3
  operations dated back, got last; what changes? Their own Accept of an open offer is set apart.
- void: a void operation that nothing has seen, taken away, changes nothing.
- readings: the end state under each other reading of the text, against the default.
- arrival: another arrival order changes the state only through two Accepts of one reign.
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import draft2 as D2
from draft2 import TEXT
from draft2_cases import describe
from model import Log, mk

DEV = {"O": ["O1", "O2"], "A": ["A1", "A2"], "B": ["B1"], "C": ["C1"], "D": ["D1", "D2"],
       "E": ["E1"]}
ACCOUNTS = list(DEV)
P_OFFER, P_ACCEPT = 0.17, 0.16

READINGS = {
    "owner_leave=state": replace(TEXT, owner_leave="state"),
    "in_its_reign=only": replace(TEXT, in_its_reign="only"),
    "above=next": replace(TEXT, above="next"),
    "gave_away=own_reign": replace(TEXT, gave_away="own_reign"),
    "drop_l1=any": replace(TEXT, drop_l1="any"),
}


def reigns_of(ops):
    """Rule 1 on a partial log, for the generator only (arrival = the log's order)."""
    g = D2.Group(ops, TEXT)
    return g


def history(rng, n_ops):
    ops = [mk("O", "O1", "Create", name="g")]
    last = {"O1": ops[0]}

    def put(o):
        ops.append(o)
        last[o.device] = o
        return o

    setup = [("Add", dict(member=m)) for m in rng.sample(["A", "B", "C", "D", "E"], 4)]
    for m in ("A", "B"):
        if rng.random() < 0.6:
            setup.append(("SetRole", dict(member=m, role="admin")))
    if rng.random() < 0.4:
        setup.append(("SetPolicy", dict(add_members="all")))
    for kind, args in setup:
        put(mk("O", "O1", kind, [ops[-1]], **args))
    nonce = 0
    for _ in range(n_ops):
        nonce += 1
        g = D2.Group(ops, TEXT)
        r = rng.random()
        offers = [o for o in ops if o.kind == "TransferOwner"]
        if r < P_OFFER:                                 # an offer
            if rng.random() < 0.75:
                acc = g.owners[-1]
                start = [h for h in g.starts[-1]]
            else:
                acc = rng.choice(ACCOUNTS)
                start = None
            dev = rng.choice(DEV[acc])
            pre = parents(rng, ops, last, dev, must=start and g.log.ops[start[0]])
            to = rng.choice([a for a in ACCOUNTS if a != acc] + ([acc] if rng.random() < 0.15 else []))
            put(mk(acc, dev, "TransferOwner", pre, nonce=nonce, to=to))
            continue
        if r < P_OFFER + P_ACCEPT and offers:            # an Accept
            t = rng.choice(offers)
            acc = t.arg("to")
            dev = rng.choice(DEV[acc])
            pre = parents(rng, ops, last, dev, must=t)
            put(mk(acc, dev, "Accept", pre, nonce=nonce, transfer=t.h))
            continue
        # the author and the target from the state as it is now, mostly
        states, _ = D2.outcome(ops, TEXT, limit=1)
        roles = states[0][0].roles if states else {}
        owner = g.owners[-1]
        admins = [a for a, r in roles.items() if r == "admin"]
        members = [a for a, r in roles.items() if r == "member"]
        u = rng.random()
        if u < 0.3:
            acc = owner
        elif u < 0.65 and admins:
            acc = rng.choice(admins)
        elif u < 0.85 and members:
            acc = rng.choice(members)
        else:
            acc = rng.choice(ACCOUNTS)
        dev = rng.choice(DEV[acc])
        others = [a for a in ACCOUNTS if a != acc]
        inside = [a for a in others if a in roles]
        x = rng.choice(inside) if inside and rng.random() < 0.8 else rng.choice(others)
        kinds = ["Add", "Remove", "Remove", "Mute", "Unmute", "Promote", "Promote", "Demote",
                 "Leave", "SetPolicy", "Devices"]
        k = rng.choice(kinds)
        pre = parents(rng, ops, last, dev)
        if k == "Promote":
            o = mk(acc, dev, "SetRole", pre, nonce=nonce, member=x, role="admin")
        elif k == "Demote":
            o = mk(acc, dev, "SetRole", pre, nonce=nonce, member=x, role="member")
        elif k == "Leave":
            o = mk(acc, dev, "Leave", pre, nonce=nonce)
        elif k == "SetPolicy":
            o = mk(acc, dev, "SetPolicy", pre, nonce=nonce, add_members=rng.choice(["all", "admins"]))
        elif k == "Devices":
            if len(DEV[acc]) < 2:
                o = mk(acc, dev, "Leave", pre, nonce=nonce)
            else:
                other = [d for d in DEV[acc] if d != dev][0]
                o = mk(acc, dev, "Devices", pre, nonce=nonce, revoke=other)
        else:
            o = mk(acc, dev, k, pre, nonce=nonce, member=x)
        put(o)
    return ops


def parents(rng, ops, last, dev, must=None):
    """After the device's own last op (honest), or from anywhere (dated back)."""
    pool = ops[1:] or ops
    if rng.random() < 0.6 and dev in last:
        base = [last[dev]]
        if rng.random() < 0.5:
            base.append(rng.choice(ops[-4:]))
    else:
        base = rng.sample(pool, min(len(pool), rng.choice([1, 1, 2])))
    if must is not None:
        base.append(must)
    # keep only an antichain-ish set: drop parents that are ancestors of others
    L = Log(ops)
    hs = {o.h for o in base}
    keep = [h for h in hs if not any(h in L.anc[q] for q in hs if q != h)]
    return keep


def late_ops(rng, ops, g, F):
    """Somebody who is out after an owner's Remove, an owner of before, or a departed admin:
    1 to 3 operations dated back."""
    L = g.log
    cands = []
    for x in ACCOUNTS:
        if x == F.owner:
            continue
        removed = any(L.ops[h].kind == "Remove" and L.ops[h].arg("member") == x
                      and g.st.get(h) and g.level(h) == 1 for h in L.order)
        old_owner = x in g.owners[:-1] and F.roles.get(x) != "admin"     # demoted or removed
        left = any(L.ops[h].kind == "Leave" and L.ops[h].author == x for h in L.order)
        if (removed and x not in F.roles) or old_owner or left:
            cands.append((x, "removed" if removed and x not in F.roles else
                          "old owner" if old_owner else "left"))
    if not cands:
        return None
    x, why = rng.choice(cands)
    new = []
    pool = list(ops)
    for i in range(rng.randint(1, 3)):
        dev = rng.choice(DEV[x])
        pre = [rng.choice(pool[:max(2, len(pool) // 2)]).h]
        if new and rng.random() < 0.5:
            pre = [new[-1].h]
        k = rng.choice(["Add", "Remove", "Mute", "Promote", "Demote", "Leave", "Devices",
                        "SetPolicy", "Offer", "Accept"])
        y = rng.choice([a for a in ACCOUNTS if a != x])
        n = 1000 + i
        if k == "Promote":
            o = mk(x, dev, "SetRole", pre, nonce=n, member=y, role="admin")
        elif k == "Demote":
            o = mk(x, dev, "SetRole", pre, nonce=n, member=y, role="member")
        elif k == "Leave":
            o = mk(x, dev, "Leave", pre, nonce=n)
        elif k == "Devices" and len(DEV[x]) > 1:
            o = mk(x, dev, "Devices", pre, nonce=n, revoke=[d for d in DEV[x] if d != dev][0])
        elif k == "SetPolicy":
            o = mk(x, dev, "SetPolicy", pre, nonce=n, add_members="all")
        elif k == "Offer":
            o = mk(x, dev, "TransferOwner", pre, nonce=n, to=rng.choice([x, y]))
        elif k == "Accept":
            offers = [q for q in ops + new if q.kind == "TransferOwner" and q.arg("to") == x]
            if offers:
                t = rng.choice(offers)
                o = mk(x, dev, "Accept", [t.h], nonce=n, transfer=t.h)
            else:
                o = mk(x, dev, "Leave", pre, nonce=n)
        elif k == "Devices":
            o = mk(x, dev, "Leave", pre, nonce=n)
        else:
            o = mk(x, dev, k, pre, nonce=n, member=y)
        new.append(o)
        pool.append(o)
    return x, why, new


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    checks = set((sys.argv[3] if len(sys.argv) > 3 else "unique,walk,late,void,readings,arrival").split(","))
    global P_OFFER, P_ACCEPT
    if len(sys.argv) > 4:
        P_OFFER, P_ACCEPT = (float(x) for x in sys.argv[4].split("/"))
    rng = random.Random(seed)
    t0 = time.time()
    n = 0
    stats = {k: 0 for k in ("histories", "reigns>=3", "open offers", "two accepted in a reign",
                            "not unique", "no solution", "walk not a solution", "walk differs",
                            "late tried", "late changed: own open offer",
                            "void tried", "void changed", "arrival changed",
                            "arrival changed, one Accept per reign")}
    rd = {k: 0 for k in READINGS}
    shown = {}

    def show(kind, ops, note=""):
        shown[kind] = shown.get(kind, 0) + 1
        if shown[kind] > 2:
            return
        L = Log(ops)
        text = L.show()
        late = {L.label(o.h) for o in ops if o.nonce >= 1000}
        text = "\n".join(("* " if line.split()[0] in late else "  ") + line[2:] for line in text.splitlines())
        print(f"\n--- {kind} {note}\n{text}")

    while time.time() - t0 < secs:
        n += 1
        ops = history(rng, rng.randint(7, 10))
        try:
            states, g = D2.outcome(ops, TEXT)
        except RecursionError:
            continue
        stats["histories"] += 1
        if len(g.owners) >= 3:
            stats["reigns>=3"] += 1
        acc_offers = {g.log.ops[h].arg("transfer") for h in g.log.order if g.log.ops[h].kind == "Accept"}
        if any(o.kind == "TransferOwner" and o.h not in acc_offers for o in ops):
            stats["open offers"] += 1
        if len(states) != 1:
            stats["not unique" if states else "no solution"] += 1
            show("not unique" if states else "no solution", ops,
                 " | ".join(describe(S) for S, _ in states))
            continue
        F, sol = states[0]
        if "walk" in checks:
            w, ok = g.walk()
            if not ok:
                stats["walk not a solution"] += 1
                show("walk not a solution", ops)
            elif w != sol:
                stats["walk differs"] += 1
                show("walk differs", ops)
        g.st = sol
        if "late" in checks:
            lo = late_ops(rng, ops, g, F)
            if lo:
                x, why, new = lo
                stats["late tried"] += 1
                arrival = g.log.order + [o.h for o in new]
                try:
                    s2, g2 = D2.outcome(ops + new, TEXT, arrival=Log(ops + new).order
                                        if False else _arrival_last(ops, new))
                except AssertionError:
                    s2 = None
                if s2 and len(s2) == 1 and s2[0][0].key() != F.key():
                    own_acc = any(o.kind == "Accept" for o in new)
                    if own_acc and s2[0][0].owner == x:
                        stats["late changed: own open offer"] += 1
                    elif why == "old owner" and s2[0][0].owner == x:
                        stats["OLD OWNER IS OWNER AGAIN"] = stats.get("OLD OWNER IS OWNER AGAIN", 0) + 1
                        show("OLD OWNER IS OWNER AGAIN", ops + new, f"{describe(F)} -> {describe(s2[0][0])}")
                    elif why in ("old owner", "left") and s2[0][0].owner == F.owner and \
                            _only_own_gives_lost(F, s2[0][0], x):
                        key = f"late changed ({why}): what they did is taken back"
                        stats[key] = stats.get(key, 0) + 1
                    else:
                        key = f"late changed ({why})"
                        stats[key] = stats.get(key, 0) + 1
                        show(key, ops + new,
                             f"({x}, {why}) {describe(F)}  ->  {describe(s2[0][0])}")
                elif s2 is not None and len(s2) != 1:
                    stats["not unique"] += 1
                    show("not unique (late)", ops + new, " | ".join(describe(S) for S, _ in s2))
        if "void" in checks:
            L = g.log
            leaves = [h for h in L.order if L.ops[h].kind not in D2.RULE2 and not sol[h]
                      and not any(h in L.ops[q].preds for q in L.order)]
            if leaves:
                h = rng.choice(leaves)
                stats["void tried"] += 1
                s3, _ = D2.outcome([o for o in ops if o.h != h], TEXT)
                if len(s3) != 1 or s3[0][0].key() != F.key():
                    stats["void changed"] += 1
                    show("void changed", ops, f"without {L.ops[h].short()}: "
                         + " | ".join(describe(S) for S, _ in s3))
        if "readings" in checks:
            for name, cfg in READINGS.items():
                s4, _ = D2.outcome(ops, cfg)
                if len(s4) != 1 or s4[0][0].key() != F.key():
                    rd[name] += 1
                    show(f"reading {name}", ops, f"{describe(F)} -> "
                         + " | ".join(describe(S) for S, _ in s4))
        if "arrival" in checks:
            L = g.log
            arr = _random_extension(rng, L)
            s5, g5 = D2.outcome(ops, TEXT, arrival=arr)
            per_reign = _accepted_offers_per_reign(g)
            if len(s5) == 1 and s5[0][0].key() != F.key():
                stats["arrival changed"] += 1
                if g5.owners == g.owners:
                    stats["arrival changed, same owners"] = stats.get("arrival changed, same owners", 0) + 1
                if per_reign <= 1 and g5.owners == g.owners:
                    stats["arrival changed, one Accept per reign"] += 1
                    show("arrival changed, one Accept per reign", ops)
            if per_reign > 1:
                stats["two accepted in a reign"] += 1
    print(f"\nseed {seed}, {time.time() - t0:.0f} s")
    for k, v in stats.items():
        print(f"  {k:40} {v}")
    print("  other readings, histories whose end state differs from the default:")
    for k, v in rd.items():
        print(f"    {k:30} {v}")


def _only_own_gives_lost(F, F2, x):
    """Placeholder: classify by hand (always False)."""
    return False


def _arrival_last(ops, new):
    return Log(ops).order + [o.h for o in new] if _ext_ok(ops, new) else Log(ops + new).order


def _ext_ok(ops, new):
    have = {o.h for o in ops}
    for o in new:
        if not all(p in have for p in o.preds):
            return False
        have.add(o.h)
    return True


def _random_extension(rng, L):
    done, out = set(), []
    while len(out) < len(L.order):
        ready = [h for h in L.order if h not in done and all(p in done for p in L.ops[h].preds)]
        h = rng.choice(ready)
        done.add(h)
        out.append(h)
    return out


def _accepted_offers_per_reign(g):
    """The most distinct offers that are candidates of one reign (rule 1), over the reigns."""
    L = g.log
    best = 0
    for k, (s, w) in enumerate(zip(g.starts, g.owners)):
        offs = set()
        for h, o in L.ops.items():
            if o.kind != "Accept":
                continue
            t = L.ops.get(o.arg("transfer"))
            if t and t.author == w and (s & L.anc[t.h]) and t.arg("to") == o.author and t.h in L.anc[h]:
                offs.add(t.h)
        best = max(best, len(offs))
    return best


if __name__ == "__main__":
    main()
