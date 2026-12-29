"""H1 to H10 of M5b-groups.md §6.4 (claude/m5b-draft 222cfc98), run against levels.py as committed
(9223857) under `decided_out`, built from the one-line descriptions in §6.4's table alone.

    python levels_h.py [name ...]      (H2 loops for ever under levels.py: run it with a timeout)

Each case prints every distinct end state that levels.py finds (one line each).
"""
from __future__ import annotations

import sys

import levels as LV
from draft_cases import add, admin, chain
from levels_cases import DECIDED_OUT, describe
from model import Log, mk

CFG = DECIDED_OUT
H = {}


def h(f):
    H[f.__name__] = f
    return f


def run(ops, kept=()):
    log = Log(ops)
    states = LV.outcome(ops, CFG, kept=kept)
    if not states:
        print("    no solution")
    for i, (S, st) in enumerate(states):
        rej = ",".join(log.ops[x].short() for x in log.order if not st[x]) or "-"
        print(f"    #{i + 1} {describe(S)}\n       void: {rej}")
    return states


@h
def H1():
    """One device of the owner removes admin A. Beside it the other gives the group to D, whom A
    had added; D accepts. §6.4: two outcomes under 9223857; §6.3: D is the owner."""
    ops, last = chain(*add("A"), *admin("A"))
    ad = mk("A", "A1", "Add", [last], member="D")
    rm = mk("O", "O1", "Remove", [last], member="A")
    t = mk("O", "O2", "TransferOwner", [ad], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    return run(ops + [ad, rm, t, acc])


@h
def H2():
    """O gives the group to D, D gives it back. §6.4: no end (the transfers go round); and O could
    never act as the owner again. §6.3: O is the owner and acts."""
    ops, last = chain(*add("D"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    t2 = mk("D", "D1", "TransferOwner", [a1], to="O")
    a2 = mk("O", "O1", "Accept", [t2], transfer=t2.h)
    act = mk("O", "O1", "Add", [a2], member="Z")
    return run(ops + [t1, a1, t2, a2, act])


@h
def H3():
    """O offers the group to D, then to E, who accepts. Much later D accepts the old offer, beside
    E's Remove(D) (and, second history, after it). §6.4: D takes the group from E; §6.3: E stays."""
    ops, last = chain(*add("D", "E"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    t2 = mk("O", "O1", "TransferOwner", [t1], to="E")
    a2 = mk("E", "E1", "Accept", [t2], transfer=t2.h)
    late = mk("E", "E1", "SetProfile", [a2], name="much later")
    a1 = mk("D", "D1", "Accept", [late], transfer=t1.h)
    print("  D accepts much later, E did nothing against D:")
    run(ops + [t1, t2, a2, late, a1])
    rmd = mk("E", "E1", "Remove", [a2], member="D")
    a1b = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    print("  D's Accept with old parents, beside E's Remove(D):")
    return run(ops + [t1, t2, a2, rmd, a1b])


@h
def H4():
    """O gave the group to D, who removed and cut O. O revokes the phone that made the offer,
    dated back. §6.4: O is the owner again; §6.3: D stays."""
    ops, last = chain(("Devices", dict(mv=1)), *add("D"))      # O has devices O1 and O2
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    rm = mk("D", "D1", "Remove", [acc], member="O")
    cut = mk("D", "D1", "Cut", [rm], member="O")
    rev = mk("O", "O2", "Devices", [last], revoke="O1", mv=2)  # dated back: parents before t
    return run(ops + [t, acc, rm, cut, rev])


@h
def H4b():
    """O to D to E. D leaves, dated back to before the Accept. §6.4: O is the owner again, E a
    member; §6.3: E stays."""
    ops, last = chain(*add("D", "E"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    t2 = mk("D", "D1", "TransferOwner", [a1], to="E")
    a2 = mk("E", "E1", "Accept", [t2], transfer=t2.h)
    lv = mk("D", "D2", "Leave", [t1])                           # beside D's Accept
    return run(ops + [t1, a1, t2, a2, lv])


@h
def H5():
    """The new owner demotes the old one, or removes them and somebody adds them again.
    §6.4: an admin for ever; §6.3: a member."""
    ops, last = chain(*add("D"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    dem = mk("D", "D1", "SetRole", [acc], member="O", role="member")
    print("  demoted:")
    run(ops + [t, acc, dem])
    rm = mk("D", "D1", "Remove", [acc], member="O")
    back = mk("D", "D1", "Add", [rm], member="O")
    print("  removed and added again:")
    return run(ops + [t, acc, rm, back])


@h
def H6():
    """An admin removed V and added Y, and is then removed and cut. They revoke a device of
    theirs, or leave, dated back. §6.4: by the revocation V is back in and Y out, by the Leave Y
    is out; §6.3: nothing changes."""
    ops, last = chain(("Devices", dict(mv=1)), *add("A", "V"), *admin("A"))
    rv = mk("A", "A1", "Remove", [last], member="V")
    ay = mk("A", "A1", "Add", [rv], member="Y")
    rma = mk("O", "O1", "Remove", [ay], member="A")
    cut = mk("O", "O1", "Cut", [rma], member="A")
    base = ops + [rv, ay, rma, cut]
    print("  nothing dated back:")
    run(base)
    rev = mk("A", "A2", "Devices", [last], revoke="A1", mv=2)
    print("  A revokes A1, dated back:")
    run(base + [rev])
    lv = mk("A", "A2", "Leave", [last])
    print("  A leaves, dated back:")
    return run(base + [lv])


@h
def H7():
    """Somebody who is muted becomes the owner. §6.4: a muted owner; §6.3: not muted."""
    ops, last = chain(*add("X"), ("Mute", dict(member="X")))
    t = mk("O", "O1", "TransferOwner", [last], to="X")
    acc = mk("X", "X1", "Accept", [t], transfer=t.h)
    return run(ops + [t, acc])


@h
def H8():
    """X is muted; admin A removes X while the owner promotes X. §6.4: text and model differ;
    §6.3: X is a muted admin."""
    ops, last = chain(*add("A", "X"), *admin("A"), ("Mute", dict(member="X")))
    rm = mk("A", "A1", "Remove", [last], member="X")
    pr = mk("O", "O1", "SetRole", [last], member="X", role="admin")
    return run(ops + [rm, pr])


@h
def H9():
    """D was removed once, while adding Z. Years later D becomes the owner. §6.4: text and model
    differ on whether Z is in; §6.3: Z stays out."""
    ops, last = chain(*add("D"), *admin("D"))
    az = mk("D", "D1", "Add", [last], member="Z")
    rm = mk("O", "O1", "Remove", [last], member="D")
    back = mk("O", "O1", "Add", [rm, az], member="D")
    t = mk("O", "O1", "TransferOwner", [back], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    print("  before the transfer:")
    run(ops + [az, rm, back])
    print("  D the owner:")
    return run(ops + [az, rm, back, t, acc])


@h
def H10():
    """The owner's two devices promote and remove X and Y; two members add them again; X and Y
    remove these two members. §6.4: two outcomes; §6.3: one, X and Y are members and can't
    remove anybody."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("M", "N", "X", "Y"))
    px = mk("O", "O1", "SetRole", [last], member="X", role="admin")
    rx = mk("O", "O2", "Remove", [last], member="X")
    py = mk("O", "O1", "SetRole", [px], member="Y", role="admin")
    ry = mk("O", "O2", "Remove", [rx], member="Y")
    mx = mk("M", "M1", "Add", [py, ry], member="X")
    ny = mk("N", "N1", "Add", [py, ry], member="Y")
    xr = mk("X", "X1", "Remove", [mx], member="N")
    yr = mk("Y", "Y1", "Remove", [ny], member="M")
    return run(ops + [px, rx, py, ry, mx, ny, xr, yr])


def main():
    for n in sys.argv[1:] or list(H):
        f = H[n]
        print(f"\n== {n}: {' '.join(f.__doc__.split())}")
        f()
        sys.stdout.flush()


if __name__ == "__main__":
    main()
