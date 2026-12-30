"""M5b-layouts §4.3, orch's rule 3: an operation whose key isn't known yet is in the log without
effect, and what builds on it goes on. Does that open anything in §6.3, now that "has seen" goes
through such operations?

    python inert_check.py [seconds [seed]]

For random histories (draft2_explore's), some operations are made inert. The state is compared
with that of the same history without them, where each operation that had one as a parent has its
parents instead (so it has seen exactly the same operations with effect). The arrival order of
the others is the same. Equal states mean that an inert operation is the same as one that was
never there.
"""
from __future__ import annotations

import random
import sys
import time

import draft2 as D2
import draft2_explore as X
from draft2_cases import describe
from model import Log, mk


def without(ops, inert):
    """The history without the inert ops; children take their parents. Returns (ops, old->new)."""
    L = Log(ops)
    new = {}
    out = []
    for h in L.order:
        o = L.ops[h]
        if h in inert:
            continue
        pre = set()
        for p in o.preds:
            stack = [p]
            while stack:
                q = stack.pop()
                if q in inert:
                    stack.extend(L.ops[q].preds)
                else:
                    pre.add(new[q])
        args = dict(o.args)
        if o.kind == "Accept" and args.get("transfer") in new:
            args["transfer"] = new[args["transfer"]]
        elif o.kind == "Accept" and args.get("transfer") in inert:
            args["transfer"] = b"\x00" * 32           # its offer is gone: it is good for nothing
        # drop parents that are ancestors of others
        Lp = {q for q in pre}
        q2 = mk(o.author, o.device, o.kind, sorted(Lp), nonce=o.nonce, **args)
        new[h] = q2.h
        out.append(q2)
    return out, new


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 60
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    rng = random.Random(seed)
    X.P_OFFER, X.P_ACCEPT = 0.25, 0.25
    t0, n, diff, shown = time.time(), 0, 0, 0
    while time.time() - t0 < secs:
        ops = X.history(rng, rng.randint(7, 10))
        L = Log(ops)
        cand = [h for h in L.order if L.ops[h].kind != "Create"]
        inert = frozenset(h for h in cand if rng.random() < 0.2)
        if not inert:
            continue
        n += 1
        arr = L.order
        a, _ = D2.outcome(ops, inert=inert, arrival=arr)
        ops2, new = without(ops, inert)
        L2 = Log(ops2)
        arr2 = [new[h] for h in arr if h not in inert]
        # an arrival order must have parents first; arr2 keeps the old order, which does
        b, _ = D2.outcome(ops2, arrival=arr2)
        ka = [S.key() for S, _ in a]
        kb = [S.key() for S, _ in b]
        if ka != kb:
            diff += 1
            if shown < 2:
                shown += 1
                print("--- differs:", [describe(S) for S, _ in a], "|", [describe(S) for S, _ in b])
                print("inert:", [L.ops[h].short() for h in inert])
                print(L.show())
    print(f"seed {seed}: {n} histories with inert operations, {diff} differ from the same without them")


if __name__ == "__main__":
    main()
