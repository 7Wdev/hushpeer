"""Random histories against the levels proposal (levels.py).

    python levels_explore.py [seconds] [seed]

The histories of walk_explore (draft_explore's, plus a Cut after half of the
owner's removals). For each history and reading:

  states!=1:<reading>   no final state, or several
  late_matters:<r>      a late op (from a device whose account lost a right)
                        stands and changes the state; by kind
  void_matters:<r>      an op that is void changes the state (dropping it
                        gives another one): should never happen
  owner:<r>             the owner is not a member
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import levels as LV
import walk_explore as WX
from explore import shrink
from levels import LTEXT
from model import Log, mk

FIXED = replace(LTEXT, promotion="adds", accept_level="L0")
FIXED2 = replace(FIXED, revoked="all", owner_leave="void")
FIXED3 = replace(FIXED2, leave_voids_accept=True, act_counts=True)
FIXED4 = replace(FIXED3, role_reset="reset")
FINAL = replace(FIXED4, owner_leave="noeffect", accept_member="member")
DECIDED = replace(FINAL, cut="concurrent", owner_in=True)
DECIDED_OUT = replace(DECIDED, cut_needs_out=True)
READINGS = {"final": FINAL, "decided": DECIDED, "decided_out": DECIDED_OUT}
KEPT = {}          # the transfers kept for the history being checked


def history(rng, steps):
    """walk_explore's histories, with transfers accepted far more often, and a
    second transfer from the owner's other device beside some of them."""
    ops, rogue = WX.history(rng, steps)
    log = Log(ops)
    extra = []
    for h in log.order:
        o = log.ops[h]
        if o.kind != "TransferOwner":
            continue
        ts = [o]
        if rng.random() < 0.4:
            others = [a for a in "ABCD" if a not in (o.arg("to"), o.author)]
            dev = o.device[:-1] + ("2" if o.device.endswith("1") else "1")
            t2 = mk(o.author, dev, "TransferOwner", list(o.preds), to=rng.choice(others))
            extra.append(t2)
            ts.append(t2)
        for t in ts:
            if not any(log.ops[x].kind == "Accept" and log.ops[x].arg("transfer") == t.h
                       for x in log.order) and rng.random() < 0.9:
                extra.append(mk(t.arg("to"), t.arg("to") + "1", "Accept", [t], transfer=t.h))
    ops = ops + extra
    # each app keeps the first transfer whose Accept it has seen: here one
    # accepted transfer for each owner, at random
    log = Log(ops)
    revoked = {log.ops[x].arg("revoke") for x in log.order if log.ops[x].kind == "Devices"}
    acc = {log.ops[x].arg("transfer") for x in log.order
           if log.ops[x].kind == "Accept" and (KEEP_MODE == "one" or log.ops[x].device not in revoked)}
    cands = {}
    for h in log.order:
        o = log.ops[h]
        if o.kind == "TransferOwner" and h in acc:
            cands.setdefault(o.author, []).append(h)
    KEPT.clear()
    for a, hs in cands.items():
        rng.shuffle(hs)
        if KEEP_MODE == "one":
            KEPT[(a, 0)] = hs[0]
            continue
        # one in every group of concurrent transfers, among those whose
        # Accept stands (here: whose device is not revoked)
        mine = []
        for h in hs:
            if not any(log.concurrent(h, k) for k in mine):
                mine.append(h)
        for i, k in enumerate(mine):
            KEPT[(a, i)] = k
    return ops, rogue


KEEP_MODE = "group"      # "one": at most one kept transfer for each owner (orch's text)


def states(ops, cfg, kept=None):
    hs = {o.h for o in ops}
    k = [h for h in (KEPT.values() if kept is None else kept) if h in hs]
    return LV.outcome(ops, cfg, kept=k)


def checks(ops, rogue):
    found = {}
    # does the choice of kept transfer change the state? (by design: apps
    # that saw different Accepts first stay apart)
    if KEPT:
        log0 = Log(ops)
        base = states(ops, DECIDED)
        for (a, _), k in KEPT.items():
            alts = [h for h in log0.order if log0.ops[h].kind == "TransferOwner"
                    and log0.ops[h].author == a and h != k and log0.concurrent(h, k)]
            for alt in alts:
                other = [alt if x == k else x for x in KEPT.values()]
                ss = states(ops, DECIDED, kept=other)
                if len(ss) == 1 and len(base) == 1 and ss[0][0].key() != base[0][0].key():
                    found["kept_matters"] = lambda xs: False
    for name, cfg in READINGS.items():
        ss = states(ops, cfg)
        if len(ss) != 1:
            found[f"states!=1:{name}"] = (lambda cfg: lambda xs: len(states(xs, cfg)) != 1)(cfg)
            continue
        S, st = ss[0]
        log = Log(ops)
        if S.flags:
            found[f"owner:{name}"] = (lambda cfg: lambda xs: _flags(xs, cfg))(cfg)
        for h in log.order:
            if any(h in log.anc[x] for x in log.order):
                continue
            late = h in rogue
            if not late and st[h]:
                continue
            ss2 = states([o for o in ops if o.h != h], cfg)
            if len(ss2) == 1 and ss2[0][0].key() != S.key():
                if not st[h]:
                    found.setdefault(f"void_matters:{name}", (lambda cfg, h: lambda xs: _matters(xs, cfg, h, False))(cfg, h))
                else:
                    kind = log.ops[h].kind
                    x = log.ops[h]
                    left = any(st[q] and log.ops[q].kind == "Leave" and log.ops[q].author == x.author
                               and h not in log.anc[q] for q in log.order)
                    fork = kind == "Devices"
                    kind += ":departed" if left else (":fork" if fork else "")
                    found.setdefault(f"late_matters:{name}:{kind}",
                                     (lambda cfg, h: lambda xs: _matters(xs, cfg, h, True))(cfg, h))
    return found


def _flags(xs, cfg):
    ss = states(xs, cfg)
    return len(ss) == 1 and bool(ss[0][0].flags)


def _matters(xs, cfg, h, stands):
    if h not in {o.h for o in xs}:
        return False
    ss = states(xs, cfg)
    if len(ss) != 1 or ss[0][1][h] != stands:
        return False
    log = Log(xs)
    if any(h in log.anc[x] for x in log.order):
        return False
    ss2 = states([o for o in xs if o.h != h], cfg)
    return len(ss2) == 1 and ss2[0][0].key() != ss[0][0].key()


def main():
    global KEEP_MODE
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 120
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    if len(sys.argv) > 3:
        KEEP_MODE = sys.argv[3]
    rng = random.Random(seed)
    t0 = time.time()
    counts, examples, runs, nlate = {}, {}, 0, 0
    while time.time() - t0 < secs:
        ops, rogue = history(rng, rng.randrange(6, 16))
        runs += 1
        nlate += len(rogue)
        for kind, shows in checks(ops, rogue).items():
            counts[kind] = counts.get(kind, 0) + 1
            if kind not in examples and kind != "kept_matters":
                try:
                    examples[kind] = shrink(ops, shows)
                except Exception as e:
                    examples[kind] = ops
                    print(f"shrink of {kind} stopped: {e!r}")
    print(f"{runs} histories, {nlate} late ops, {time.time() - t0:.0f} s, seed {seed}")
    for kind in sorted(counts):
        print(f"  {kind:32} {counts[kind]:5}  ({100 * counts[kind] / runs:.2f} %)")
    for kind in sorted(examples):
        ops = examples[kind]
        print(f"\n== {kind}: {len(ops)} ops")
        print(Log(ops).show())
        for name, cfg in READINGS.items():
            ss = states(ops, cfg)
            for S, st in ss:
                rej = ",".join(Log(ops).label(h) for h in Log(ops).order if not st[h]) or "-"
                print(f"  {name:6} rejected[{rej}] owner={S.owner} roles={sorted(S.roles.items())} "
                      f"muted={sorted(S.muted)} policy={S.policy} revoked={sorted(S.revoked)} {S.flags}")
            if not ss:
                print(f"  {name:6} no solution")


if __name__ == "__main__":
    main()
