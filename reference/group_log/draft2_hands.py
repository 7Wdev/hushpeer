"""Groups that change hands many times, for the eighth draft's rule 1 (92972563): the starts of
the reigns are pruned from the last reign back to the first.

    python draft2_hands.py [seconds [seed [mode]]]
        mode: honest (default) or mixed

honest: a group whose owner hands it on 1 to 9 times, mostly among three accounts, so that the
same owners come back. In each reign the owner's first device (and sometimes an admin) acts, and
the owner's other device does 0 to 2 things too late: it hasn't heard of the offer yet. What the
next owners do later has often seen those late ones. Nothing is dated back and nobody cheats, so
what must come out is plain: everything in the order written, the late ones left out, an owner of
before an admin who isn't muted. The model's end state (by the order of work, checked against
every equation; by the full solver as well where it's small) is compared with that, under both
orders of pruning.

mixed: the same backbone of hand-overs, and 3 to 8 operations by anybody with parents from
anywhere (dated back). Checks: one end state (full solver, if small), the walk equal to it, a void
leaf taken away changes nothing, and another arrival order with the same owners changes nothing.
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

FORWARD = replace(TEXT, prune="forward")
PEOPLE = ["O", "A", "B", "C", "D", "E", "Y", "Z"]
SOLVE_MAX = 16          # free operations up to which the full solver is run as well


def dev(x, i):
    return f"{x}{i}"


class Honest:
    """The plain meaning of an honest history: a dict account -> [role, muted]."""

    def __init__(self, owner):
        self.owner = owner
        self.p = {owner: ["owner", False]}

    def inside(self):
        return [x for x in self.p if self.p[x][0] != "out"]

    def apply(self, author, kind, x=None, role=None):
        if kind == "Add":
            self.p[x] = ["member", False]
        elif kind == "Remove":
            self.p[x] = ["out", False]
        elif kind == "SetRole":
            self.p[x][0] = role
        elif kind == "Mute":
            self.p[x][1] = True
        elif kind == "Unmute":
            self.p[x][1] = False

    def hand_on(self, new):
        self.p[self.owner] = ["admin", False]
        self.p[new] = ["owner", False]
        self.owner = new

    def key(self):
        roles = tuple(sorted((x, r[0]) for x, r in self.p.items() if r[0] != "out"))
        muted = tuple(sorted(x for x, r in self.p.items() if r[0] not in ("out", "owner") and r[1]))
        return self.owner, roles, muted


def model_key(S):
    return S.owner, tuple(sorted(S.roles.items())), tuple(sorted(S.muted))


def honest_act(rng, H, author, level):
    """An act that the author may do by HLD §10.4, and its target."""
    out = [x for x in PEOPLE if x not in H.inside()]
    others = [x for x in H.inside() if x != author and x != H.owner]
    choices = []
    if out:
        choices += [("Add", x, None) for x in out]
    for x in others:
        r = H.p[x][0]
        if level == 1 or r == "member":
            choices += [("Remove", x, None), ("Mute" if not H.p[x][1] else "Unmute", x, None)]
            if r == "member":
                choices.append(("SetRole", x, "admin"))
        if level == 1 and r == "admin":
            choices.append(("SetRole", x, "member"))
    return rng.choice(choices) if choices else None


def make(rng, kind, x, role, author, device, preds, nonce):
    if kind == "SetRole":
        return mk(author, device, kind, preds, nonce=nonce, member=x, role=role)
    return mk(author, device, kind, preds, nonce=nonce, member=x)


def honest(rng, hands):
    ops = [mk("O", "O1", "Create", name="g")]
    H = Honest("O")
    tip = ops[0]
    nonce = 0
    for x in PEOPLE[1:]:
        if rng.random() < 0.8:
            nonce += 1
            tip = mk("O", "O1", "Add", [tip], nonce=nonce, member=x)
            ops.append(tip)
            H.apply("O", "Add", x)
    pool = rng.sample(["O", "A", "D", "E"], 3)        # who the group goes round among
    late_pending = []                                 # late ops nobody on time has seen yet
    late = []
    for _ in range(hands):
        w = H.owner
        for _ in range(rng.randint(0, 2)):            # on time, by the owner or an admin
            admins = [x for x in H.inside() if H.p[x][0] == "admin"]
            if admins and rng.random() < 0.3:
                a, lv = rng.choice(admins), 2
            else:
                a, lv = w, 1
            act = honest_act(rng, H, a, lv)
            if act is None:
                continue
            nonce += 1
            preds = [tip] + late_pending
            late_pending = []
            tip = make(rng, *act, a, dev(a, 1), preds, nonce)
            ops.append(tip)
            H.apply(a, act[0], act[1], act[2])
        before_offer = tip
        prev = before_offer
        snap = Honest(w)
        snap.p = {k: list(v) for k, v in H.p.items()}
        for _ in range(rng.choice([0, 1, 1, 2])):     # too late, by the owner's other device
            act = honest_act(rng, snap, w, 1)
            if act is None:
                break
            nonce += 1
            o = make(rng, *act, w, dev(w, 2), [prev], nonce)
            snap.apply(w, act[0], act[1], act[2])
            ops.append(o)
            late.append(o)
            prev = o
        if prev is not before_offer:
            late_pending.append(prev)
        nxt = rng.choice([x for x in pool if x != w])
        if H.p.get(nxt, ["out"])[0] == "out":
            nonce += 1
            tip = mk(w, dev(w, 1), "Add", [tip], nonce=nonce, member=nxt)
            ops.append(tip)
            H.apply(w, "Add", nxt)
        nonce += 1
        t = mk(w, dev(w, 1), "TransferOwner", [tip], nonce=nonce, to=nxt)
        ops.append(t)
        nonce += 1
        preds = [t] + (late_pending if rng.random() < 0.5 else [])
        if len(preds) > 1:
            late_pending = []
        tip = mk(nxt, dev(nxt, 1), "Accept", preds, nonce=nonce, transfer=t.h)
        ops.append(tip)
        H.hand_on(nxt)
    return ops, H, late


def mixed(rng, hands):
    ops, H, late = honest(rng, hands)
    nonce = 5000
    for _ in range(rng.randint(3, 8)):
        nonce += 1
        a = rng.choice(PEOPLE)
        d = dev(a, rng.choice([1, 2]))
        pre = rng.sample(ops, rng.choice([1, 1, 2]))
        L = Log(ops)
        hs = {o.h for o in pre}
        pre = [h for h in hs if not any(h in L.anc[q] for q in hs if q != h)]
        x = rng.choice([p for p in PEOPLE if p != a])
        k = rng.choice(["Add", "Remove", "Mute", "Unmute", "Promote", "Demote", "Leave",
                        "Devices", "Offer", "Accept"])
        if k == "Promote":
            o = mk(a, d, "SetRole", pre, nonce=nonce, member=x, role="admin")
        elif k == "Demote":
            o = mk(a, d, "SetRole", pre, nonce=nonce, member=x, role="member")
        elif k == "Leave":
            o = mk(a, d, "Leave", pre, nonce=nonce)
        elif k == "Devices":
            o = mk(a, d, "Devices", pre, nonce=nonce, revoke=dev(a, 3 - int(d[-1])))
        elif k == "Offer":
            o = mk(a, d, "TransferOwner", pre, nonce=nonce, to=x)
        elif k == "Accept":
            offers = [q for q in ops if q.kind == "TransferOwner" and q.arg("to") == a]
            if not offers:
                continue
            t = rng.choice(offers)
            o = mk(a, d, "Accept", list(set(pre) | {t.h}), nonce=nonce, transfer=t.h)
        else:
            o = mk(a, d, k, pre, nonce=nonce, member=x)
        ops.append(o)
    return ops


def end_state(ops, cfg, arrival=None, solve=True):
    """(state key or None, how): by the walk, checked; and by the solver if small."""
    g = D2.Group(ops, cfg, arrival)
    sol, ok = g.walk()
    if not ok:
        return None, "walk not a solution", g
    F = g.final(sol)
    free = sum(1 for o in ops if o.kind not in D2.RULE2)
    if solve and free <= SOLVE_MAX:
        states = g.run()
        if len(states) != 1:
            return None, f"{len(states)} solutions", g
        if states[0][0].key() != F.key():
            return None, "walk differs from the solution", g
    return F, "ok", g


def random_extension(rng, L):
    done, out = set(), []
    while len(out) < len(L.order):
        ready = [h for h in L.order if h not in done and all(p in done for p in L.ops[h].preds)]
        h = rng.choice(ready)
        done.add(h)
        out.append(h)
    return out


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    mode = sys.argv[3] if len(sys.argv) > 3 else "honest"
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
        if mode == "honest":
            ops, H, late = honest(rng, hands)
            bump(f"histories, {hands} hands")
            want = H.key()
            if sum(1 for o in ops if o.kind not in D2.RULE2) <= SOLVE_MAX:
                bump("full solver run too (back)")
            for name, cfg in (("back", TEXT), ("forward", FORWARD)):
                F, how, g = end_state(ops, cfg, solve=(name == "back"))
                if F is None:
                    bump(f"{name}: {how}")
                    show(f"{name}: {how}", ops, "")
                    continue
                if model_key(F) != want:
                    bump(f"{name}: wrong, {hands} hands")
                    if name == "back":
                        show("back: wrong", ops, f"want {want}, got {describe(F)}")
                if name == "back":
                    stood = [o for o in late if g.st.get(o.h)]
                    if stood:
                        bump("back: a late op stands")
        else:
            ops = mixed(rng, hands)
            bump("histories")
            F, how, g = end_state(ops, TEXT)
            if F is None:
                bump(how)
                show(how, ops, "")
                continue
            bump(f"reigns {len(g.owners)}")
            if sum(1 for o in ops if o.kind not in D2.RULE2) <= SOLVE_MAX:
                bump("full solver run too")
            L, sol = g.log, g.st
            leaves = [h for h in L.order if L.ops[h].kind not in D2.RULE2 and not sol.get(h)
                      and not any(h in L.ops[q].preds for q in L.order)]
            if leaves:
                h = rng.choice(leaves)
                bump("void tried")
                F2, how2, _ = end_state([o for o in ops if o.h != h], TEXT)
                if F2 is None or F2.key() != F.key():
                    bump("void changed")
                    show("void changed", ops, f"without {L.ops[h].short()}")
            arr = random_extension(rng, L)
            F3, how3, g3 = end_state(ops, TEXT, arrival=arr, solve=False)
            if F3 is None:
                bump(f"arrival: {how3}")
            elif g3.owners == g.owners:
                bump("arrival tried, same owners")
                if F3.key() != F.key():
                    bump("ARRIVAL CHANGED, SAME OWNERS")
                    show("arrival changed", ops, f"{describe(F)} -> {describe(F3)}")
    print(f"\nseed {seed}, mode {mode}, {time.time() - t0:.0f} s")
    for k in sorted(stats):
        print(f"  {k:40} {stats[k]}")


if __name__ == "__main__":
    main()
