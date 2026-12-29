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
from model import Log

FIXED = replace(LTEXT, promotion="adds", accept_level="L0")
FIXED2 = replace(FIXED, revoked="all", owner_leave="void")
FIXED3 = replace(FIXED2, leave_voids_accept=True, act_counts=True)
FIXED4 = replace(FIXED3, role_reset="reset")
FINAL = replace(FIXED4, owner_leave="noeffect", accept_member="member")
READINGS = {"text": LTEXT, "fixed3": FIXED3, "fixed4": FIXED4, "final": FINAL}


def states(ops, cfg):
    return LV.outcome(ops, cfg)


def checks(ops, rogue):
    found = {}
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
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 120
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    rng = random.Random(seed)
    t0 = time.time()
    counts, examples, runs, nlate = {}, {}, 0, 0
    while time.time() - t0 < secs:
        ops, rogue = WX.history(rng, rng.randrange(6, 16))
        runs += 1
        nlate += len(rogue)
        for kind, shows in checks(ops, rogue).items():
            counts[kind] = counts.get(kind, 0) + 1
            if kind not in examples:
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
