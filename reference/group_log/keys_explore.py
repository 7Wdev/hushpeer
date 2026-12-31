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


def cheat_ops(rng, ops, g, F, added, inside=False):
    """outside: no rights today. inside: a member or admin today, who also writes in its own name:
    dated-back Removes, Leaves, and Adds with join keys of its own (and then that newcomer's
    first Devices, forged)."""
    L = g.log
    if inside:
        cands = [x for x in F.roles if x != F.owner]
    else:
        cands = [x for x in H.PEOPLE if x != F.owner and (x not in F.roles or
                 (x in g.owners[:-1] and F.roles.get(x) != "admin"))]
    cands = [x for x in cands if any(o.author == x for o in ops)]
    if not cands:
        return None
    c = rng.choice(cands)
    key = T(f"{c}1")
    pool = list(ops)
    new = []
    if inside:
        for i in range(rng.randint(1, 3)):
            pre = [rng.choice(pool[:max(2, len(pool) * 2 // 3)]).h]
            if new and rng.random() < 0.5:
                pre = [new[-1].h]
            y = rng.choice([p for p in H.PEOPLE if p != c])
            n = 8000 + i
            k = rng.choice(["Remove", "Leave", "Add", "Add", "Mute", "Promote"])
            dev = f"{c}{rng.choice([1, 2])}"
            if k == "Leave":
                o = mk(c, dev, "Leave", pre, nonce=n, key=T(dev))
                new.append(o)
            elif k == "Add":
                j = f"j:{y}:c{n}"
                o = mk(c, dev, "Add", pre, nonce=n, key=T(dev), member=y, join=j)
                fd = mk(y, f"{y}1", "Devices", [o.h], nonce=n, key=key,
                        keys=((f"{y}1", key), (f"{y}9", key)), revoke=None, join=j)
                new += [o, fd]
                added.setdefault(c, []).append(y)
            elif k == "Promote":
                o = mk(c, dev, "SetRole", pre, nonce=n, key=T(dev), member=y, role="admin",
                       keys=((f"{y}1", key),))
                new.append(o)
            else:
                o = mk(c, dev, k, pre, nonce=n, key=T(dev), member=y)
                new.append(o)
            pool += new[-2:] if k == "Add" else new[-1:]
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
                joins = [o.arg("join") for o in pool if o.kind == "Add" and o.arg("member") == y]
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


def thief_ops(rng, ops, F):
    """A stolen phone: V1 links V3, then V3 revokes V1 (both honest, last). The thief writes 1 to
    3 operations with V1's true key, dated back to anywhere or after the revocation: acts as V's
    role allows or not, a Leave, an offer (accepted by an accomplice with its true key), an
    Accept of an open offer to V, a link (a Devices naming V2, V3 or a device that isn't in the
    manifest, with the thief's key), a revocation of V2 or V3."""
    V = F.owner if rng.random() < 0.35 else rng.choice(sorted(F.roles))
    L = Log(ops)
    heads = [h for h in L.order if not any(h in L.ops[q].preds for q in L.order)]
    ln = mk(V, f"{V}1", "Devices", heads, nonce=7001, key=T(f"{V}1"), keys=((f"{V}3", T(f"{V}3")),),
            revoke=None, join=None)
    rv = mk(V, f"{V}3", "Devices", [ln.h], nonce=7002, key=T(f"{V}3"), keys=(), revoke=f"{V}1", join=None)
    honest = [ln, rv]
    pool = ops + honest
    new, kinds = [], set()
    for i in range(rng.randint(1, 3)):
        r = rng.random()
        if r < 0.6:
            pre = [rng.choice(ops[1:] or ops).h]                    # dated back
        elif r < 0.8 and new:
            pre = [new[-1].h]
        else:
            pre = [rv.h]                                            # not dated back
        y = rng.choice([p for p in H.PEOPLE if p != V])
        n = 7100 + i
        k = rng.choice(["act", "act", "Leave", "Offer", "Accept", "Link", "Revoke"])
        dev, key = f"{V}1", T(f"{V}1")
        if k == "act":
            a = rng.choice(["Remove", "Mute", "Add", "Promote", "Demote"])
            if a == "Promote":
                o = mk(V, dev, "SetRole", pre, nonce=n, key=key, member=y, role="admin", keys=((f"{y}1", T(f"{y}1")),))
            elif a == "Demote":
                o = mk(V, dev, "SetRole", pre, nonce=n, key=key, member=y, role="member")
            elif a == "Add":
                o = mk(V, dev, "Add", pre, nonce=n, key=key, member=y, join=f"j:{y}:t{n}")
            else:
                o = mk(V, dev, a, pre, nonce=n, key=key, member=y)
            new.append(o)
        elif k == "Leave":
            new.append(mk(V, dev, "Leave", pre, nonce=n, key=key))
        elif k == "Offer":
            t = mk(V, dev, "TransferOwner", pre, nonce=n, key=key, to=y, keys=((f"{y}1", T(f"{y}1")),))
            a = mk(y, f"{y}1", "Accept", [t.h], nonce=n, key=T(f"{y}1"), transfer=t.h)
            new += [t, a]
        elif k == "Accept":
            offers = [q for q in pool if q.kind == "TransferOwner" and q.arg("to") == V]
            if not offers:
                continue
            t = rng.choice(offers)
            new.append(mk(V, dev, "Accept", list({t.h} | set(pre)), nonce=n, key=key, transfer=t.h))
        elif k == "Link":
            d = rng.choice([f"{V}2", f"{V}3", f"{V}9"])
            new.append(mk(V, dev, "Devices", pre, nonce=n, key=key, keys=((d, "k:thief"),), revoke=None, join=None))
        else:
            d = rng.choice([f"{V}2", f"{V}3"])
            new.append(mk(V, dev, "Devices", pre, nonce=n, key=key, keys=(), revoke=d, join=None))
        L2 = Log(pool + new)
        after = rv.h in L2.anc[new[-2 if k == "Offer" else -1].h]
        kinds.add(k + ("(after)" if after else "(back)"))
        pool += new[-2:] if k == "Offer" else new[-1:]
    return V, honest, new, kinds


def place_first(arr, ops, new):
    """Each new op as early as its parents allow."""
    out = list(arr)
    for o in new:
        pos = max((out.index(p) for p in o.preds), default=0)
        out.insert(pos + 1, o.h)
    return out


def closed(ops, sub):
    """The ops of `sub` whose parents are all in ops or in what is kept of `sub`."""
    have = {o.h for o in ops}
    out = []
    for o in sub:                                  # `sub` is in an order with parents first
        if all(p in have for p in o.preds):
            out.append(o)
            have.add(o.h)
    return out


def allowed(new, c):
    """What the cheat may do anyway: its own-name ops; (the lying adder, known) the forged first
    Devices of somebody, signed with a join key; and anything in the name of somebody whom it
    promotes or adds itself in these ops (§4.3, "what is left": an admin can promote X with keys
    of their own and act as X; an adder can be a plain member in the newcomer's name)."""
    own = [o for o in new if o.author == c]
    named = {o.arg("member") for o in own if o.kind in ("Add", "SetRole") and o.arg("role") != "member"}
    liar = [o for o in new if o.author != c and ((o.kind == "Devices" and o.arg("join"))
                                                 or o.author in named)]
    return own, liar


def solve(ops, arrival=None, sessions=None, inert=frozenset()):
    """The state by the walk, checked against every equation; None if that fails."""
    g = K.KeyGroup(ops, TEXT, arrival, sessions=sessions, kcfg=KCFG, inert=inert)
    sol, ok = g.walk()
    if not ok:
        return None, g
    return g.final(sol), g


THIEF = False


def thief_round(rng, part, bump, show):
    hands = rng.randint(1, 9)
    mixed = rng.random() < 0.5
    raw = H.mixed(rng, hands) if mixed else H.honest(rng, hands)[0]
    ops, added = keyed(raw, rng, part)
    F, g = solve(ops, [o.h for o in ops])
    if F is None:
        return
    V, honest, new, kinds = thief_ops(rng, ops, F)
    if not new:
        return
    base_ops = ops + honest
    arr = [o.h for o in base_ops]
    ses = sessions_all(base_ops)
    ses[(V, f"{V}3")] = T(f"{V}3")
    cls = ("passphrase: " if any(k.startswith(("Offer", "Revoke")) for k in kinds) else "") + "+".join(sorted(kinds))
    bump("thief histories")
    for place in ("first", "last"):
        arrc = place_first(arr, base_ops, new) if place == "first" else arr + [o.h for o in new]
        for name, sess in (("no sessions", None), ("sessions", ses)):
            F0, _ = solve(base_ops, arr, sess)
            F1, g1 = solve(base_ops + new, arrc, sess)
            if F0 is None or F1 is None:
                bump("thief: walk not a solution")
                continue
            bump(f"thief tried ({place}, {name})")
            if F0.key() != F1.key():
                bump(f"THIEF CHANGED ({place}, {name}) [{cls}]")
                show(f"thief changed ({place}, {name}) [{cls}]", base_ops + new,
                     f"V={V}: {describe(F0)} -> {describe(F1)}")


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    part = (sys.argv[3] if len(sys.argv) > 3 else "full") == "part"
    global KCFG, THIEF
    places = ("last",)
    for kv in sys.argv[4:]:                       # readings, e.g. devices=seen; v9; v10; thief
        if kv in ("v9", "v10", "v11", "v12", "v12on"):
            KCFG = {"v9": K.V9, "v10": K.V10, "v11": K.V11, "v12": K.V12, "v12on": K.V12_ON}[kv]
            continue
        if kv == "thief":
            THIEF = True
            continue
        k, v = kv.split("=")
        if k == "place":
            places = ("first", "last") if v == "both" else (v,)
            continue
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
        if THIEF:
            thief_round(rng, part, bump, show)
            continue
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
        # cheats: outside (no rights today) and inside (a member or admin today)
        for inside in (False, True):
            lo = cheat_ops(rng, ops, g, F, {k: list(v) for k, v in added.items()}, inside)
            if not lo or not lo[1]:
                continue
            c, new = lo
            who = "inside" if inside else "outside"
            own, liar = allowed(new, c)
            for place in places:
                arrc = place_first(arr, ops, new) if place == "first" else arr + [o.h for o in new]
                for name, sess in (("no sessions", None), ("sessions", ses)):
                    tag = f"{who}, {place}, {name}"
                    F3, g3 = solve(ops + new, arrc, sess)
                    keep = set(o.h for o in own + liar)
                    forged = frozenset(o.h for o in new if o.h not in keep)
                    F4, g4 = solve(ops + new, arrc, sess, inert=forged)
                    bump(f"cheat tried ({tag})")
                    if F3 is None or F4 is None:
                        bump(f"cheat ({tag}): walk not a solution")
                        continue
                    if F3.key() != F4.key():
                        bump(f"FORGERIES CHANGED THE STATE ({tag})")
                        show(f"forgeries changed ({tag})", ops + new,
                             f"cheat {c}: own+allowed {describe(F4)} -> all {describe(F3)}")
                    base_k = (F if name == "no sessions" else Fs)
                    if not inside and base_k is not None:
                        F5, _ = solve(ops + new, arrc, sess,
                                      inert=frozenset(o.h for o in new if o.author != c))
                        if F5 is not None and F5.key() != base_k.key():
                            bump(f"OUTSIDE CHEAT'S OWN OPS CHANGED ({tag})")
                            show(f"own ops changed ({tag})", ops + new, f"cheat {c}: {describe(base_k)} -> {describe(F5)}")
                        if liar and F4.key() != (F5.key() if F5 else None):
                            bump(f"lying adder, known ({tag})")
    print(f"\nseed {seed}, lists {'part' if part else 'full'}, {KCFG}, {time.time() - t0:.0f} s")
    for k in sorted(stats):
        print(f"  {k:44} {stats[k]}")


if __name__ == "__main__":
    main()
