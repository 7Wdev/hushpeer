"""Random histories against orch's walk (walk.py).

    python walk_explore.py [seconds] [seed]

The histories are draft_explore's (forks from an early point, two devices for
each account, late ops, transfers with Seen and Accept), and the owner's app
writes a Cut after half of its removals.

  no_end:<reading>      the walk did not end within 4n+8 walks
  input_order           the same set given in another order gave another state
  late_void_matters     a late op that is void in the end still changes the
                        state (dropping it gives another state): the list
  late_stands_matters   a late op stands and changes the state
  owner                 not exactly one owner who is a member, or a rank breach
  diff:<switch>         WTEXT and one reading changed reach different states
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import draft_explore as X
import walk as W
from model import Log, mk
from explore import shrink
from walk import WTEXT

SWITCHES = {
    "list_mode=reasons": replace(WTEXT, list_mode="reasons"),
    "gave=all_but_restrictions": replace(WTEXT, gave="all_but_restrictions"),
    "cut=concurrent": replace(WTEXT, cut="concurrent"),
}


def history(rng, steps):
    ops, rogue = X.history(rng, steps)
    log = Log(ops)
    extra = []
    for h in log.order:
        o = log.ops[h]
        if o.author == "O" and o.kind == "Remove" and rng.random() < 0.5:
            extra.append(mk("O", o.device, "Cut", [o], member=o.arg("member")))
    return ops + extra, rogue


def state(ops, cfg=WTEXT):
    try:
        S, w = W.outcome(ops, cfg)
    except RuntimeError:
        return None, None
    return S, w


def key(S):
    return None if S is None else (S.key(), tuple(sorted(S.revoked)))


def checks(ops, rogue, rng):
    found = {}
    S, w = state(ops)
    if S is None:
        found["no_end:text"] = lambda xs: state(xs)[0] is None
        return found
    for name, cfg in SWITCHES.items():
        S2, w2 = state(ops, cfg)
        if S2 is None:
            found[f"no_end:{name}"] = (lambda cfg: lambda xs: state(xs, cfg)[0] is None)(cfg)
        elif key(S2) != key(S):
            found[f"diff:{name}"] = (lambda cfg: lambda xs: _differs(xs, cfg))(cfg)
    xs = list(ops)
    rng.shuffle(xs)
    if key(state(xs)[0]) != key(S):
        found["input_order"] = lambda ys: key(state(list(reversed(ys)))[0]) != key(state(ys)[0])
    log = w.log
    for h in rogue:
        if any(h in log.anc[x] for x in log.order):
            continue
        S2, _ = state([o for o in ops if o.h != h])
        if key(S2) != key(S):
            kind = "late_stands_matters" if w.status[h] else "late_void_matters"
            found.setdefault(kind, (lambda h: lambda ys: _late_matters(ys, h, kind == "late_stands_matters"))(h))
    if X._owner_bad(S):
        found["owner"] = lambda ys: X._owner_bad(state(ys)[0])
    return found


def _differs(xs, cfg):
    a, _ = state(xs)
    b, _ = state(xs, cfg)
    return a is not None and b is not None and key(a) != key(b)


def _late_matters(ys, h, stands):
    if h not in {o.h for o in ys}:
        return False
    S, w = state(ys)
    if S is None or bool(w.status[h]) != stands:
        return False
    if any(h in w.log.anc[x] for x in w.log.order):
        return False
    S2, _ = state([o for o in ys if o.h != h])
    return key(S2) != key(S)


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 120
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    rng = random.Random(seed)
    t0 = time.time()
    counts, examples, runs, nlate, walks = {}, {}, 0, 0, []
    while time.time() - t0 < secs:
        ops, rogue = history(rng, rng.randrange(6, 16))
        runs += 1
        nlate += len(rogue)
        S, w = state(ops)
        if w is not None:
            walks.append(w.restarts + 1)
        for kind, shows in checks(ops, rogue, rng).items():
            counts[kind] = counts.get(kind, 0) + 1
            if kind not in examples:
                try:
                    examples[kind] = shrink(ops, shows)
                except Exception as e:
                    examples[kind] = ops
                    print(f"shrink of {kind} stopped: {e!r}")
    print(f"{runs} histories, {nlate} late ops, {time.time() - t0:.0f} s, seed {seed}; "
          f"walks per history: max {max(walks)}, mean {sum(walks) / len(walks):.2f}")
    for kind in sorted(counts):
        print(f"  {kind:28} {counts[kind]:5}  ({100 * counts[kind] / runs:.2f} %)")
    for kind in sorted(examples):
        ops = examples[kind]
        print(f"\n== {kind}: {len(ops)} ops")
        print(Log(ops).show())
        rows = [("WTEXT", WTEXT)]
        if kind.startswith("diff:") or kind.startswith("no_end:") and kind != "no_end:text":
            rows.append(("SWITCH", SWITCHES[kind.split(":", 1)[1]]))
        for name, cfg in rows:
            S, w = state(ops, cfg)
            if S is None:
                print(f"  {name:7} does not end")
                continue
            lst = ",".join(sorted(w.log.label(h) for h in w.void_list)) or "-"
            rej = ",".join(w.log.label(h) for h in w.log.order if not w.status[h]) or "-"
            print(f"  {name:7} walks={w.restarts + 1} list[{lst}] rejected[{rej}] {X.describe(S)}")


if __name__ == "__main__":
    main()
