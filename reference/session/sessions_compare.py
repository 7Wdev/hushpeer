"""Runs the scenarios of sessions_tests.py under rule 6 v1 and v2 (orch's proposal), side by side.

Usage: python sessions_compare.py [v1|v2|v3|both|all] [name ...]

For each scenario it prints every check under each version, and what it cost: renewals made and
setup copies sent (fragments / 19). A check of v1's tests that fails under v2 is a change of
behaviour, not necessarily a fault: the `finding_*` checks are meant to fail once a loss is gone.
"""

import sys
import time

import sessions_tests as T
from sessions_sim import Sim

CONTACT_SETUP_FRAGMENTS = 19


def run(version, name, f):
    results = []

    def check(label, cond, detail=""):
        results.append((label, bool(cond), detail))

    T.check = check
    Sim.RULE6 = version
    Sim.INSTANCES = []
    t0 = time.time()
    f()
    renews = sum(len(s.events("renew")) for s in Sim.INSTANCES)
    frags = sum(1 for s in Sim.INSTANCES for env in s.h.refs if env[1] == 3)
    return results, renews, frags / CONTACT_SETUP_FRAGMENTS, time.time() - t0


def main():
    args = sys.argv[1:]
    versions = ["v1", "v2"]
    if args and args[0] in ("v1", "v2", "v3", "both", "all"):
        versions = {"both": ["v1", "v2"], "all": ["v1", "v2", "v3"]}.get(args[0], [args[0]])
        args = args[1:]
    want = set(args)
    for name, f in T.TESTS:
        if want and name not in want:
            continue
        print(name, flush=True)
        out = {v: run(v, name, f) for v in versions}
        labels = [r[0] for r in out[versions[0]][0]]
        for i, label in enumerate(labels):
            cells = []
            for v in versions:
                res = out[v][0]
                ok, detail = (res[i][1], res[i][2]) if i < len(res) else (None, "")
                cells.append(f"{v} {'ok  ' if ok else 'FAIL'}" + (f" ({detail})" if detail != "" and not ok else ""))
            print(f"  {' | '.join(cells)}  {label}")
        for v in versions:
            _, renews, setups, dt = out[v]
            print(f"  {v}: renewals {renews}, setup copies sent {setups:.0f}, {dt:.1f} s")


if __name__ == "__main__":
    main()
