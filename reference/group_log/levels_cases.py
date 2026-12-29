"""Cases for orch's "levels" proposal (levels.py).

    python levels_cases.py [name ...]
"""
from __future__ import annotations

import sys
from dataclasses import replace

import draft_cases as DC
import levels as LV
from levels import LTEXT
from model import Log, mk

CASES = {}
chain, add, admin = DC.chain, DC.add, DC.admin


def case(f):
    CASES[f.__name__] = f
    return f


def describe(S):
    roles = " ".join(f"{a}:{r[0]}" for a, r in sorted(S.roles.items()))
    extra = []
    if S.muted:
        extra.append("muted=" + ",".join(sorted(S.muted)))
    extra.append("policy=" + ",".join(f"{k}:{v}" for k, v in sorted(S.policy.items())))
    prof = {k: v for k, v in S.profile.items() if k != "name" or v != "g"}
    if prof:
        extra.append("profile=" + ",".join(f"{k}:{v}" for k, v in sorted(prof.items())))
    if S.revoked:
        extra.append("revoked=" + ",".join(sorted(S.revoked)))
    if S.flags:
        extra.append("BREACH: " + "; ".join(S.flags))
    return f"owner={S.owner} [{roles}] " + " ".join(extra)


def show(ops, readings, quiet=False):
    log = Log(ops)
    if not quiet:
        print(log.show())
    out = {}
    for name, cfg in readings:
        states = LV.outcome(ops, cfg)
        out[name] = states
        if not states:
            print(f"  {name:24} no solution")
        for i, (S, st) in enumerate(states):
            rej = ",".join(log.label(h) for h in log.order if not st[h]) or "-"
            tag = f"{name} #{i + 1}" if len(states) > 1 else name
            print(f"  {tag:24} rejected[{rej}] {describe(S)}")
    return out


def one(ops, cfg=LTEXT):
    states = LV.outcome(ops, cfg)
    assert len(states) == 1, f"{len(states)} states"
    return states[0]


ADDS = replace(LTEXT, promotion="adds")
ACC0 = replace(LTEXT, accept_level="L0")


# --------------------------------------------------------------------------
# Question 2: does a level depend on a later one?

def _membership_cycle():
    """add_members=all. Members M1 and M2 each add somebody, Ra and Pa; the
    owner's two devices promote one each. Ra closes adding (voids M2's Add of
    Pa, an L3 op); Pa removes M1 (voids M1's Add of Ra). Whether Pa and Ra are
    admins (L2) depends on the members' Adds (L3), which depend on them."""
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("M1", "M2"))
    s = mk("M1", "M11", "Add", [p0], member="Ra")
    q = mk("M2", "M21", "Add", [p0], member="Pa")
    pr_r = mk("O", "O1", "SetRole", [s], member="Ra", role="admin")
    pr_p = mk("O", "O2", "SetRole", [q], member="Pa", role="admin")
    r = mk("Ra", "Ra1", "SetPolicy", [pr_r], add_members="admins")
    p = mk("Pa", "Pa1", "Remove", [pr_p], member="M1")
    return ops + [s, q, pr_r, pr_p, r, p]


@case
def membership_cycle():
    """A level depends on a later one through membership: two final states.
    A promotion of somebody who isn't in "has no effect", so Pa's and Ra's
    level (2) waits for the members' Adds (3), and each of those is voided by
    the other one's L2 op. Two solutions: Pa wins (M1 out, Ra never in) or Ra
    wins (adding closed, Pa never in). If a standing promotion also makes its
    target a member ("adds"), the levels need no L3 op and there is one."""
    ops = _membership_cycle()
    out = show(ops, [("never adds (text)", LTEXT), ("promotion adds", ADDS)])
    assert len(out["never adds (text)"]) == 2
    assert len(out["promotion adds"]) == 1


@case
def accept_cycle():
    """The other cross-level dependency: "void by the owner's own accepted
    transfer" waits for the Accept, which is its author's op (L2 here) and can
    be voided by the owner (L1). O2 transfers to admin A; A accepts; O1, at the
    same moment, mutes A. If the Mute stands, A's Accept is void, the transfer
    isn't accepted, so nothing voids the Mute; if the Accept stands, the
    transfer voids O1's Mute. Two states. With the Accept at level 0 (like a
    Leave: one's own consent), one."""
    ops, last = chain(*add("A"), *admin("A"))
    t = mk("O", "O2", "TransferOwner", [last], to="A")
    acc = mk("A", "A1", "Accept", [t], transfer=t.h)
    m = mk("O", "O1", "Mute", [last], member="A", cutoff=0)
    out = show(ops + [t, acc, m], [("Accept at author's level", LTEXT), ("Accept at level 0", ACC0)])
    assert len(out["Accept at author's level"]) == 2
    assert len(out["Accept at level 0"]) == 1


@case
def void_by_a_loser():
    """A voids in A by an op that loses in B. Admin A removes member X while
    admin B promotes X. B: "a promotion goes before an admin's concurrent
    Remove": X stays, as admin. But A's Remove stood in A, so X's concurrent
    member ops are void: X's Add of Z is lost although nobody removed X."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("A", "B", "X"), *admin("A", "B"))
    xa = mk("X", "X1", "Add", [last], member="Z")
    rm = mk("A", "A1", "Remove", [last], member="X")
    pr = mk("B", "B1", "SetRole", [last], member="X", role="admin")
    S, st = one(ops + [xa, rm, pr])
    out = show(ops + [xa, rm, pr], [("text", LTEXT), ("an act counts only if it counts in B",
                                                      replace(LTEXT, act_counts=True))])
    assert S.roles.get("X") == "admin" and "Z" not in S.roles
    assert "Z" in out["an act counts only if it counts in B"][0][0].roles


# --------------------------------------------------------------------------
# Question 1: the counterexamples of the walk, and F1 to F7

@case
def walk_counterexamples():
    """The three list_grows histories: no list, so the late op voids nothing
    for good."""
    import walk_cases as WC  # noqa: F401  (the histories are rebuilt here)
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("A", "Y", "C"), *admin("A"))
    y1 = mk("Y", "Y1", "Add", [p0], member="Z")
    c1 = mk("C", "C1", "Add", [p0], member="W1")
    c2 = mk("C", "C1", "Add", [c1], member="W2")
    c3 = mk("C", "C1", "Add", [c2], member="W3")
    x = mk("A", "A1", "Remove", [c3], member="Y")
    e = mk("C", "C1", "Add", [c3], member="W4")
    k = mk("O", "O1", "Remove", [e, y1], member="A")
    S, _ = one(ops + [y1, c1, c2, c3, x, e, k])
    print(f"  removed admin's late Remove(Y): Z in = {'Z' in S.roles}")
    assert "Z" in S.roles
    c1 = mk("C", "C1", "Add", [p0], member="W1")
    x = mk("A", "A1", "Remove", [c1], member="Y")
    e = mk("C", "C1", "Add", [c1], member="W2")
    k = mk("O", "O1", "Remove", [e], member="A")
    S, _ = one(ops + [y1, c1, x, e, k])
    print(f"  honest: Z in = {'Z' in S.roles}")
    assert "Z" in S.roles
    rv = mk("Y", "Y1", "Devices", [p0], revoke="Y2", mv=2)
    thief = mk("Y", "Y2", "Add", [k], member="T")
    S, st = one(ops + [rv, c1, x, e, k, thief])
    print(f"  revocation: Y2 revoked = {'Y2' in S.revoked}, thief's later Add stands = {'T' in S.roles}")
    assert "Y2" in S.revoked and "T" not in S.roles


@case
def f_cases():
    """The draft's F2 to F7 under the levels."""
    rows = []

    def check(name, ops, test, cfg=LTEXT):
        states = LV.outcome(ops, cfg)
        if len(states) != 1:
            rows.append((name, f"{len(states)} states", False))
            return
        S, st = states[0]
        rows.append((name, describe(S), test(S, st)))

    ops, last = chain(*add("A", "B", "X"), *admin("A", "B"))
    p = mk("B", "B1", "SetRole", [last], member="X", role="admin")
    xo = mk("X", "X1", "SetProfile", [p], name="by X")
    a0 = mk("A", "A1", "SetProfile", [last], picture="a")
    r = mk("A", "A1", "Remove", [a0], member="X")
    check("F2 admin promoted while removed", ops + [p, xo, a0, r],
          lambda S, st: S.roles.get("X") == "admin" and not S.flags)
    ops, last = chain(*add("D"))
    later = mk("O", "O1", "SetProfile", [last], name="later")
    lv = mk("D", "D1", "Leave", [last])
    rv = mk("D", "D2", "Devices", [later], revoke="D1", mv=2)
    check("F3 old Leave vs revocation", ops + [later, lv, rv],
          lambda S, st: st[rv.h] and not st[lv.h] and "D" in S.roles)
    r1 = mk("D", "D1", "Devices", [last], revoke="D2", mv=2)
    r2 = mk("D", "D2", "Devices", [later], revoke="D1", mv=3)
    check("F3 two revocations", ops + [later, r1, r2], lambda S, st: st[r2.h] and not st[r1.h])
    ops, last = chain(*add("A", "C"), *admin("A"))
    dm = mk("O", "O1", "SetRole", [last], member="A", role="member")
    ra = mk("A", "A2", "Remove", [last], member="C")
    ro = mk("O", "O1", "Remove", [dm, ra], member="C")
    check("F4 owner's Remove after admin's", ops + [dm, ra, ro], lambda S, st: "C" not in S.roles)
    ops, last = chain(*add("A"), *admin("A"))
    az = mk("A", "A1", "Add", [last], member="Z")
    pz = mk("O", "O1", "SetRole", [az], member="Z", role="admin")
    check("F4 owner promotes admin's add", ops + [az, pz], lambda S, st: S.roles.get("Z") == "admin")
    dm = mk("O", "O2", "SetRole", [last], member="A", role="member")
    check("F4 void Add revived", ops + [dm, az, pz], lambda S, st: "Z" not in S.roles)
    ops, last = chain(*add("C"))
    lv = mk("C", "C2", "Leave", [last])
    pr = mk("O", "O1", "SetRole", [last], member="C", role="admin")
    check("F5 left member promoted", ops + [lv, pr], lambda S, st: "C" not in S.roles)
    ops, last = chain(*add("A", "X"), *admin("A"))
    rm = mk("O", "O1", "Remove", [last], member="X")
    pr = mk("A", "A1", "SetRole", [last], member="X", role="admin")
    check("F5 owner's removal held", ops + [rm, pr], lambda S, st: "X" not in S.roles)
    ops, last = chain(*add("A", "D"), *admin("A"))
    pr = mk("A", "A1", "SetRole", [last], member="D", role="admin")
    x = mk("A", "A2", "SetProfile", [last], picture="y")
    rm = mk("A", "A2", "Remove", [x], member="D")
    check("F2 one admin, two devices (promotion wins)", ops + [pr, x, rm],
          lambda S, st: S.roles.get("D") == "admin")
    ops, last = chain(*add("A"), *admin("A"))
    t = mk("O", "O2", "TransferOwner", [last], to="A")
    m = mk("O", "O1", "Mute", [last], member="A", cutoff=0)
    check("F6 unaccepted transfer", ops + [t, m], lambda S, st: "A" in S.muted)
    ops, last = chain(*add("A", "D"), *admin("A"))
    m = mk("A", "A1", "Mute", [last], member="D", cutoff=0)
    t = mk("O", "O2", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    check("F6 admin's Mute vs transfer", ops + [m, t, acc], lambda S, st: S.owner == "D")
    check("F6 admin's Mute vs transfer, Accept at L0", ops + [m, t, acc],
          lambda S, st: S.owner == "D", ACC0)
    ops, last = chain(*add("A", "C"), *admin("A"))
    ro = mk("O", "O1", "SetPolicy", [last], send="admins_only")
    am = mk("A", "A1", "SetPolicy", [last], add_members="all")
    check("F7 by field", ops + [ro, am],
          lambda S, st: S.policy == {"send": "admins_only", "add_members": "all"})
    op = mk("A", "A1", "SetPolicy", [last], send="all")
    check("F7 admins_only beats all", ops + [ro, op], lambda S, st: S.policy["send"] == "admins_only")
    bad = 0
    for name, d, ok in rows:
        bad += not ok
        print(f"  {name:44} {'ok' if ok else 'STILL WRONG'}\n      {d}")
    assert bad == 1        # F6 admin's Mute vs transfer (literal Accept level)


# --------------------------------------------------------------------------
# Question 3: maximal operations

@case
def superseded_owner_remove():
    """The owner removes X; admin A, having seen it, adds X again. The Add is
    the only maximal op about X: X is in. B lets an admin undo the owner's
    removal; HLD §10.4 lets admins add anybody, so that is consistent with
    the table; whether only the owner may undo the owner's word is for the
    owner to decide. With a Cut as well, X is in but every op of X is void."""
    ops, last = chain(*add("A", "X"), *admin("A"), ("SetPolicy", dict(add_members="all")))
    rm = mk("O", "O1", "Remove", [last], member="X")
    back = mk("A", "A1", "Add", [rm], member="X")
    xa = mk("X", "X1", "Add", [back], member="Z")
    S, _ = one(ops + [rm, back, xa])
    cut = mk("O", "O1", "Cut", [rm], member="X")
    back2 = mk("A", "A1", "Add", [cut], member="X")
    xa2 = mk("X", "X1", "Add", [back2], member="Z")
    S2, _ = one(ops + [rm, cut, back2, xa2])
    print(f"  re-added by an admin: X in = {'X' in S.roles}, X's Add stands = {'Z' in S.roles}")
    print(f"  after a Cut:          X in = {'X' in S2.roles}, X's Add stands = {'Z' in S2.roles}")
    assert "X" in S.roles and "Z" in S.roles and "X" in S2.roles and "Z" not in S2.roles


@case
def superseded_mute():
    """Maximal per kind, or over all ops about X? The owner mutes X; then an
    admin, having seen it, writes an Add of X (X already in). Over all ops
    about X the Add is maximal and the Mute isn't: X would be unmuted by an Add
    that changed nothing. By kind (the model), X stays muted. B should say
    "maximal among the ops of the same kind"."""
    ops, last = chain(*add("A", "X"), *admin("A"))
    m = mk("O", "O1", "Mute", [last], member="X", cutoff=0)
    again = mk("A", "A1", "Add", [m], member="X")
    S, _ = one(ops + [m, again])
    print(f"  by kind (the model): X muted = {'X' in S.muted}")
    assert "X" in S.muted


@case
def role_tie_two_owner_devices():
    """The owner's two devices: one demotes X, then promotes X again; the
    other, not seeing either, demotes X. B has no rule between an owner's
    promotion and an owner's demotion."""
    ops, last = chain(*add("X"), *admin("X"))
    d1 = mk("O", "O1", "SetRole", [last], member="X", role="member")
    p1 = mk("O", "O1", "SetRole", [d1], member="X", role="admin")
    d2 = mk("O", "O2", "SetRole", [last], member="X", role="member")
    out = show(ops + [d1, p1, d2], [("tie: demote", LTEXT), ("tie: promote", replace(LTEXT, role_tie="promote"))])
    assert out["tie: demote"][0][0].roles["X"] == "member"
    assert out["tie: promote"][0][0].roles["X"] == "admin"


# --------------------------------------------------------------------------
# Question 4: late operations and the hidden helper

@case
def hidden_helper():
    """Removed admin X, with a changed app, promotes helper Y with parents from
    before its removal; Y then adds Z on that parent alone. X's promotion is L2
    and concurrent with the owner's Remove(X): void. Y's level comes from its
    standing ancestors: a member, so Y's Add has no right."""
    ops, last = chain(*add("X", "Y"), *admin("X"))
    r0 = mk("O", "O1", "Remove", [last], member="X")
    f = mk("X", "X1", "SetRole", [last], member="Y", role="admin")
    g = mk("Y", "Y1", "Add", [f], member="Z")
    S, st = one(ops + [r0, f, g])
    show(ops + [r0, f, g], [("text", LTEXT)])
    assert not st[f.h] and not st[g.h] and "Z" not in S.roles


@case
def revoked_gave_or_all():
    """A stolen admin phone reopens a read-only group and unmutes a member;
    the owner revokes it. "Voids only what one gave": both stand."""
    ops, p0 = chain(*add("H"), ("SetPolicy", dict(send="admins_only")),
                    ("Mute", dict(member="H", cutoff=0)))
    op = mk("O", "O2", "SetPolicy", [p0], send="all")
    un = mk("O", "O2", "Unmute", [p0], member="H")
    rv = mk("O", "O1", "Devices", [p0], revoke="O2", mv=2)
    out = show(ops + [op, un, rv], [("gave (as before)", LTEXT), ("all", replace(LTEXT, revoked="all"))])
    S = out["gave (as before)"][0][0]
    assert "H" not in S.muted
    assert "H" in out["all"][0][0].muted


FIX2 = replace(LTEXT, promotion="adds", accept_level="L0", revoked="all", owner_leave="void")
FIX3 = replace(FIX2, leave_voids_accept=True, act_counts=True)
FIX4 = replace(FIX3, role_reset="reset")


@case
def readded_admin_keeps_role():
    """B takes X's role from the maximal SetRole about X, whatever came between.
    The owner removes admin X; member M (add_members=all) adds X again; X's old
    promotion is the maximal SetRole, so X is an admin again, by a member's
    Add - and an admin's level then hangs on an L3 op. With a Remove ending the
    role, X is back as a member."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("M", "X"), *admin("X"))
    rm = mk("O", "O1", "Remove", [last], member="X")
    back = mk("M", "M1", "Add", [rm], member="X")
    xr = mk("X", "X1", "Remove", [back], member="M")
    out = show(ops + [rm, back, xr], [("fixed3 (role kept)", FIX3), ("role ends with Remove", FIX4)])
    assert out["fixed3 (role kept)"][0][0].roles.get("X") == "admin"
    assert "M" not in out["fixed3 (role kept)"][0][0].roles
    assert out["role ends with Remove"][0][0].roles.get("X") == "member"
    assert "M" in out["role ends with Remove"][0][0].roles


@case
def departed_admin_still_removes():
    """"One's own Leave voids only what one gave": admin A leaves, and with a
    changed app writes Remove(D) with parents from before its Leave, at any
    time later. It stands, in every reading, until the owner writes Cut(A)
    (or a Remove(A), which voids A's concurrent ops)."""
    ops, last = chain(*add("A", "D"), *admin("A"))
    lv = mk("A", "A1", "Leave", [last])
    later = mk("O", "O1", "SetProfile", [lv], name="much later")
    rm = mk("A", "A1", "Remove", [last], member="D")
    S, st = one(ops + [lv, later, rm], FIX3)
    cut = mk("O", "O1", "Cut", [later], member="A")
    S2, st2 = one(ops + [lv, later, rm, cut], FIX3)
    show(ops + [lv, later, rm], [("fixed3", FIX3)])
    print(f"  with Cut(A) afterwards: D in = {'D' in S2.roles}")
    assert "D" not in S.roles and "D" in S2.roles


@case
def new_owner_leaves_while_accepting():
    """B accepts ownership on one device and leaves on the other. As proposed
    both stand and the owner is not a member. With one's Leave voiding one's
    concurrent Accept, O stays owner."""
    ops, last = chain(*add("B"))
    t = mk("O", "O1", "TransferOwner", [last], to="B")
    lv = mk("B", "B2", "Leave", [last])
    acc = mk("B", "B1", "Accept", [t], transfer=t.h)
    out = show(ops + [t, lv, acc], [("fixed2", FIX2), ("fixed3", FIX3)])
    assert out["fixed2"][0][0].flags
    assert out["fixed3"][0][0].owner == "O" and not out["fixed3"][0][0].flags


@case
def owner_leaves():
    """B says a Leave takes its author out; for the owner that leaves a
    group without an owner. The draft (step 6) and HLD §10.4: an owner leaves
    only after transferring."""
    ops, last = chain(*add("B"))
    lv = mk("O", "O1", "Leave", [last])
    out = show(ops + [lv], [("as proposed", LTEXT), ("owner's Leave void", replace(LTEXT, owner_leave="void")),
                            ("no effect", replace(LTEXT, owner_leave="noeffect"))])
    assert out["as proposed"][0][0].flags and not out["owner's Leave void"][0][0].flags
    assert out["no effect"][0][0].roles.get("O") == "owner"


@case
def two_transfers_need_seen():
    """Two concurrent transfers by the owner's two devices, both accepted:
    each voids the other (own accepted transfer), and the equations have two
    solutions, in every reading. §6.6's Seen has to settle them before; that
    is not modelled here."""
    ops, last = chain(*add("Y", "Z"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="Y")
    t2 = mk("O", "O2", "TransferOwner", [last], to="Z")
    a1 = mk("Y", "Y1", "Accept", [t1], transfer=t1.h)
    a2 = mk("Z", "Z1", "Accept", [t2], transfer=t2.h)
    out = show(ops + [t1, t2, a1, a2], [("final", FINAL)])
    assert len(out["final"]) == 2


FINAL = replace(FIX4, owner_leave="noeffect", accept_member="member")


DECIDED = replace(FINAL, cut="concurrent", owner_in=True)
DECIDED_OUT = replace(DECIDED, cut_needs_out=True)


def _two_transfers():
    ops, last = chain(*add("Y", "Z"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="Y")
    t2 = mk("O", "O2", "TransferOwner", [last], to="Z")
    a1 = mk("Y", "Y1", "Accept", [t1], transfer=t1.h)
    a2 = mk("Z", "Z1", "Accept", [t2], transfer=t2.h)
    return ops + [t1, t2, a1, a2], t1, t2


@case
def two_transfers_kept():
    """Orch's decision: each app keeps the first transfer whose Accept it has
    seen, an input beside the set. One kept: one state. But the state is then
    a function of the set *and* of what the app saw first: an app that saw
    Y's Accept first and one that saw Z's first stay apart for ever."""
    ops, t1, t2 = _two_transfers()
    for kept in ((), (t1.h,), (t2.h,)):
        ss = LV.outcome(ops, DECIDED, kept=kept)
        name = "kept " + ({t1.h: "T(Y)", t2.h: "T(Z)"}[kept[0]] if kept else "nothing")
        print(f"  {name:14} states={len(ss)} owners={[S.owner for S, _ in ss]}")
    assert len(LV.outcome(ops, DECIDED, kept=(t1.h,))) == 1
    assert LV.outcome(ops, DECIDED, kept=(t1.h,))[0][0].owner == "Y"
    assert LV.outcome(ops, DECIDED, kept=(t2.h,))[0][0].owner == "Z"


@case
def manifest_fork():
    """Orch's decision: of two Devices with the same manifest_version, the
    devices that either revokes are revoked. D1 and D2 revoke each other at
    version 2: both are revoked, and an Add that D2 writes later is void."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("D"))
    r1 = mk("D", "D1", "Devices", [last], revoke="D2", mv=2)
    r2 = mk("D", "D2", "Devices", [last], revoke="D1", mv=2)
    late = mk("D", "D2", "Add", [r1, r2], member="T")
    S, st = one(ops + [r1, r2, late], DECIDED)
    print(f"  revoked={sorted(S.revoked)}; D2's later Add stands: {st[late.h]}")
    assert S.revoked == {"D1", "D2"} and not st[late.h]


@case
def departed_admin_decided():
    """Orch's decision: a departed admin's late restrictions stand until the
    owner's Cut. The same history as departed_admin_still_removes, under the
    decided rules (Cut voids what is concurrent with it)."""
    ops, last = chain(*add("A", "D"), *admin("A"))
    lv = mk("A", "A1", "Leave", [last])
    later = mk("O", "O1", "SetProfile", [lv], name="much later")
    rm = mk("A", "A1", "Remove", [last], member="D")
    S, st = one(ops + [lv, later, rm], DECIDED)
    cut = mk("O", "O1", "Cut", [later], member="A")
    S2, st2 = one(ops + [lv, later, rm, cut], DECIDED)
    print(f"  without Cut: D in = {'D' in S.roles}; with Cut(A) after: D in = {'D' in S2.roles}")
    assert "D" not in S.roles and "D" in S2.roles


@case
def cut_then_added_again():
    """Orch's decision on Cut: it voids what is concurrent with it. The owner
    removes X and cuts X; later an admin adds X again, and X adds Z. Under
    "not an ancestor" X's Add is void for ever; under "concurrent" it stands,
    and X's late ops from before the Cut are still void."""
    ops, last = chain(*add("A", "X"), *admin("A"), ("SetPolicy", dict(add_members="all")))
    old = mk("X", "X1", "Add", [last], member="W")          # late: concurrent with the Cut
    rm = mk("O", "O1", "Remove", [last], member="X")
    cut = mk("O", "O1", "Cut", [rm], member="X")
    back = mk("A", "A1", "Add", [cut], member="X")
    xa = mk("X", "X1", "Add", [back], member="Z")
    ops2 = ops + [old, rm, cut, back, xa]
    a, _ = one(ops2, FINAL)
    b, st = one(ops2, DECIDED)
    print(f"  not an ancestor: Z in = {'Z' in a.roles}; concurrent: Z in = {'Z' in b.roles}, "
          f"W (X's op concurrent with the Cut) in = {'W' in b.roles}")
    assert "Z" not in a.roles and "Z" in b.roles and "W" not in b.roles


@case
def cut_with_cut_as_ancestor():
    """Orch's question. Somebody cut who writes with the Cut as an ancestor,
    without being added again, is out in its standing ancestors and has no
    right - if the Cut's own ancestors have X out. If they don't (the owner
    cut X before removing X, or without having seen X's Leave), X writes with
    the Cut as parent and stands. Here: admin A leaves; the owner, not having
    seen the Leave, cuts A; A writes Remove(D) after the Cut. Concurrent Cut:
    it stands (D is removed by somebody who left). With "a Cut needs X out in
    its ancestors", that Cut has no right; the owner removes A first, and then
    every op with the Cut as ancestor has A out."""
    ops, last = chain(*add("A", "D"), *admin("A"))
    lv = mk("A", "A1", "Leave", [last])
    cut = mk("O", "O1", "Cut", [last], member="A")
    rm = mk("A", "A1", "Remove", [cut], member="D")
    S, st = one(ops + [lv, cut, rm], DECIDED)
    S2, st2 = one(ops + [lv, cut, rm], DECIDED_OUT)
    # the owner removes first, then cuts
    rma = mk("O", "O1", "Remove", [last], member="A")
    cut2 = mk("O", "O1", "Cut", [rma], member="A")
    rm2 = mk("A", "A1", "Remove", [cut2], member="D")
    S3, st3 = one(ops + [lv, rma, cut2, rm2], DECIDED_OUT)
    print(f"  concurrent Cut: A's Remove(D) after the Cut stands = {st[rm.h]}")
    print(f"  Cut needs A out: that Cut stands = {st2[cut.h]}; "
          f"after Remove(A) + Cut(A), A's Remove(D) stands = {st3[rm2.h]}")
    assert st[rm.h] and "D" not in S.roles
    assert not st2[cut.h]
    assert not st3[rm2.h] and "D" in S3.roles


@case
def admin_removes_incoming_owner():
    """Found by the random search after the decisions: the owner transfers to
    D; admin A, who has seen the transfer but not D's Accept, removes D. D's
    Accept stands, so D is owner, and A's Remove counts in B: the owner is not
    a member. Fix: the owner is always in, and an act against the owner
    doesn't count (so it voids none of D's ops either)."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("A", "D"), *admin("A"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    dadd = mk("D", "D2", "Add", [t], member="Z")            # D's member op beside the Accept
    rm = mk("A", "A1", "Remove", [t], member="D")
    ops2 = ops + [t, acc, dadd, rm]
    out = show(ops2, [("before", replace(DECIDED, owner_in=False)), ("owner always in", DECIDED)])
    assert out["before"][0][0].flags
    S = out["owner always in"][0][0]
    assert S.owner == "D" and S.roles["D"] == "owner" and "Z" in S.roles


def main():
    names = sys.argv[1:] or list(CASES)
    fails = 0
    for n in names:
        f = CASES[n]
        print(f"\n== {n}\n   {f.__doc__.strip().splitlines()[0]}")
        try:
            f()
        except AssertionError as e:
            fails += 1
            print(f"  FAILED {e!r}")
    print(f"\n{len(names)} cases, {fails} failures")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
