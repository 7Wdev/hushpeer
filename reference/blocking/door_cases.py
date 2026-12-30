"""Cases for door.py: what §3.4 says it gives.

    python door_cases.py
"""
import sys

import door as D
from door import DAY, HOUR, TEXT

CASES = {}


def case(f):
    CASES[f.__name__] = f
    return f


class Ops:
    def __init__(self):
        self.ops, self.n = [], 0

    def add(self, t, kind, *args):
        self.n += 1
        self.ops.append((t, self.n, kind, *args))
        return self.n


@case
def series():
    """A Tom who comes back by one public copy as soon as the door opens: 2 hours, about a day,
    about 12 days, 60 days."""
    o = Ops()
    P = ("public", "p1")
    t = 0
    seen = []
    for i in range(5):
        acc = f"T{i}"
        o.add(t, "came", acc, P)
        o.add(t + 1000, "block", acc, "Tom")
        o.add(t + 1000, "word", acc)
        a = D.answer(o.ops, t + 1000)
        assert a[P][0] == "wait"
        w = a[P][1] - (t + 1000)
        seen.append(w)
        t = a[P][1] + 60_000                        # he comes back a minute after it opens
    print("  w:", [f"{w / HOUR:.2f} h" for w in seen])
    assert seen[0] == 2 * HOUR and abs(seen[1] - DAY) < HOUR and seen[-1] == 60 * DAY


@case
def given_key_dead():
    """A given key by which a blocked person came is dead, whoever else has it; an account that
    came by two keys closes both."""
    o = Ops()
    G1, G2, G3 = ("given", "max"), ("given", "anna"), ("given", "ben")
    o.add(10, "came", "Max", G1)
    o.add(20, "came", "Tom", G1)
    o.add(21, "came", "Tom", G2)
    o.add(30, "block", "Tom", "Tom")
    a = D.answer(o.ops, 100)
    assert a[G1] == ("new key",) and a[G2] == ("new key",)
    o.add(40, "came", "Ben", G3)
    assert D.answer(o.ops, 100)[G3] == ("in",)


@case
def open_now():
    """Open now ends the running times. Under 814ce468's "the door remembers" (not in 3017f557's
    "Exactly") strangers would still come one by one."""
    o = Ops()
    P = ("public", "p1")
    o.add(0, "came", "T0", P)
    o.add(1, "block", "T0", "Tom")
    o.add(1, "word", "T0")
    o.add(10 * HOUR, "came", "T1", P)
    o.add(10 * HOUR + 1, "block", "T1", "Tom")
    o.add(10 * HOUR + 1, "word", "T1")
    assert D.answer(o.ops, 11 * HOUR)[P][0] == "wait"
    o.add(12 * HOUR, "open_now")
    a = D.answer(o.ops, 12 * HOUR + 1)
    assert a[P] == ("in",)                       # "Exactly": no memory
    m = D.answer(o.ops, 12 * HOUR + 1, D.Readings(trickle=True))
    print("  after Open now, with the memory of 814ce468's text:", m[P])
    assert m[P][0] == "trickle"
    b = D.answer(o.ops, 12 * HOUR + 1, D.Readings(trickle=True, open_now="memory"))
    assert b[P] == ("in",)


@case
def intro_rest():
    """A friend's introductions rest 90 days, a year from the second time on."""
    o = Ops()
    F = ("intro", "Clara")
    o.add(0, "came", "N1", F)
    o.add(1, "block", "N1", "Tom")
    o.add(1, "word", "N1")
    assert D.answer(o.ops, 89 * DAY)[F][0] == "plain" and D.answer(o.ops, 91 * DAY)[F] == ("in",)
    o.add(100 * DAY, "came", "N2", F)
    o.add(100 * DAY + 1, "block", "N2", "Tom2")
    o.add(100 * DAY + 1, "word", "N2")
    assert D.answer(o.ops, 400 * DAY)[F][0] == "plain" and D.answer(o.ops, 466 * DAY)[F] == ("in",)


@case
def group_closed():
    """At V's word on somebody who came by a group: whoever V hasn't written to alone needs
    another key, until "Let members write to me again"."""
    o = Ops()
    G = ("group", "g")
    o.add(0, "came", "T", G)
    o.add(1, "came", "Ann", G)
    o.add(2, "wrote", "Ann")
    o.add(3, "block", "T", "Tom")
    o.add(3, "word", "T")
    a = D.answer(o.ops, 10)
    assert a[G][0] == "new key" and "Ann" in a[G][1]
    o.add(20, "let_members", "g")
    assert D.answer(o.ops, 30)[G] == ("in",)


@case
def table_values():
    """The table of 31 steps: T[0] = 2^30, T[30] = 2^29, decreasing."""
    T = D.table("round")
    assert T[0] == 1 << 30 and T[30] == 1 << 29 and all(a > b for a, b in zip(T, T[1:]))
    print("  T =", T)
    F = D.table("floor")
    print("  rounded down differs at d =", [d for d in range(31) if T[d] != F[d]])


def main():
    fails = 0
    for n, f in CASES.items():
        print(f"== {n}: {' '.join(f.__doc__.split())}")
        try:
            f()
        except AssertionError as e:
            fails += 1
            print(f"  FAILED {e!r}")
    print(f"{len(CASES)} cases, {fails} failures")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
