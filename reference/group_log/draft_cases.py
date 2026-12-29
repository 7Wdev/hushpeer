"""The shortest histories for each open spot of the draft's §6.3 (draft.py).

    python draft_cases.py            every case
    python draft_cases.py <name>     one

Each case asserts what it shows. O is the owner (devices O1, O2); A and B are
admins where a case says so; others are members.
"""
from __future__ import annotations

import sys
from dataclasses import replace

import draft as D
from draft import DTEXT
from model import Log, mk

CASES = {}


def case(f):
    CASES[f.__name__] = f
    return f


def chain(*steps):
    ops = [mk("O", "O1", "Create", name="g")]
    for kind, args in steps:
        ops.append(mk("O", "O1", kind, [ops[-1]], **args))
    return ops, ops[-1]


def add(*ms):
    return [("Add", dict(member=m)) for m in ms]


def admin(*ms):
    return [("SetRole", dict(member=m, role="admin")) for m in ms]


def run(ops, cfg=DTEXT):
    S, n, d = D.outcome(ops, cfg)
    return S, n, d


def describe(S):
    if S is None:
        return "no solution"
    roles = " ".join(f"{a}:{r[0]}" for a, r in sorted(S.roles.items()))
    extra = []
    if S.muted:
        extra.append("muted=" + ",".join(sorted(S.muted)))
    extra.append("policy=" + ",".join(f"{k}:{v}" for k, v in sorted(S.policy.items())))
    prof = {k: v for k, v in S.profile.items() if k != "name" or v != "g"}
    if prof:
        extra.append("profile=" + ",".join(f"{k}:{v}" for k, v in sorted(prof.items())))
    if S.flags:
        extra.append("BREACH: " + "; ".join(S.flags))
    return f"owner={S.owner} [{roles}] " + " ".join(extra)


def show(ops, readings):
    log = Log(ops)
    print(log.show().replace("\n", "\n", ))
    out = {}
    for name, cfg in readings:
        S, n, d = run(ops, cfg)
        out[name] = (S, n, d)
        rej = ",".join(log.label(h) for h in log.order if not d.status.get(h)) or "-"
        ns = f" states={n}" if cfg.stand == "final" else ""
        print(f"  {name:24}{ns} rejected[{rej}] {describe(S)}")
    return out


def flip(build, want, tries=300):
    for n in range(tries):
        ops = build(n)
        if want(ops):
            return ops
    raise AssertionError("no nonce found")


def before(ops, a, b):
    L = Log(ops)
    return L.pos[a.h] < L.pos[b.h]


FINAL = replace(DTEXT, stand="final")


# --------------------------------------------------------------------------
# Step 4: "a concurrent operation that stands" - so far, or in the end?

@case
def stands_so_far_or_in_the_end():
    """Rank 0 is walked first, so in a single walk a Leave stands before any
    Mute or Remove is looked at, and nothing voids it: "a Leave only by the
    revocation". Read as a fixed point ("final"), the owner's concurrent Mute
    voids D's Leave (row "mutes its author") and D stays. The text's own
    sentence on Leave rules out "final", so the walk is a single pass; the next
    cases show what a single pass leaves open."""
    ops, last = chain(*add("D"))
    m = mk("O", "O2", "Mute", [last], member="D", cutoff=0)
    lv = mk("D", "D1", "Leave", [last])
    out = show(ops + [m, lv], [("pass", DTEXT), ("final", FINAL)])
    assert "D" not in out["pass"][0].roles
    assert "D" in out["final"][0].roles


@case
def rank0_revocation_sorts_later():
    """Within rank 0, the walk goes by (depth, hash). A stolen phone D1 writes
    Leave with old parents; D's other device revokes D1, with parents further
    on. The Leave sorts first and stands, and then voids the revocation by the
    row "is Leave of its author" (the revocation is D's too). §6.3 says the
    opposite twice: "Devices can't be undone by anybody, and a Leave only by
    the revocation of the device that made it". Read as a fixed point the two
    void each other: two states. Who writes with older parents wins, and a
    thief chooses its parents."""
    ops, last = chain(*add("D"))
    later = mk("O", "O1", "SetProfile", [last], name="later")
    lv = mk("D", "D1", "Leave", [last])
    rv = mk("D", "D2", "Devices", [later], revoke="D1")
    out = show(ops + [later, lv, rv], [("pass", DTEXT), ("final", FINAL)])
    S, n, d = out["pass"]
    assert "D" not in S.roles and not d.status[rv.h]  # the Leave stands, the revocation is void
    assert out["final"][1] == 2


@case
def same_rank_lookahead():
    """Within one rank, a voider that sorts later has not been walked yet.
    Admin B promotes X; X, now admin, sets the name; admin A, who has not seen
    the promotion, removes X, one op deeper. Both are rank 2. The walk meets
    X's SetProfile before A's Remove(X), so it stands although a concurrent
    operation that stands removes its author. Step 5 starts again only for an
    Add or Unmute. And A, an admin, has removed X, an admin."""
    def build(n):
        ops, last = chain(*add("A", "B", "X"), *admin("A", "B"))
        p = mk("B", "B1", "SetRole", [last], member="X", role="admin")
        xo = mk("X", "X1", "SetProfile", [p], name="by X")
        a0 = mk("A", "A1", "SetProfile", [last], nonce=n, picture="a")
        r = mk("A", "A1", "Remove", [a0], member="X")
        return ops + [p, xo, a0, r]
    ops = flip(build, lambda o: before(o, o[-3], o[-1]))
    out = show(ops, [("pass", DTEXT), ("final", FINAL)])
    S = out["pass"][0]
    assert S.profile["name"] == "by X" and "X" not in S.roles and S.flags
    assert out["final"][0].profile["name"] == "g"


# --------------------------------------------------------------------------
# Step 4: ancestors of a later rank are not walked yet

@case
def later_rank_ancestor_counted_standing():
    """The owner demotes admin A; A, not seeing it, removes C; the owner then
    removes C, having seen both. The owner's Remove (rank 1) is walked before
    A's (rank 2). Counting the unwalked ancestor as standing, C is already gone
    in the owner's ancestors, so the owner's Remove has no right; A's Remove
    is then void (demoted). Nobody removed C."""
    ops, last = chain(*add("A", "C"), *admin("A"))
    dm = mk("O", "O1", "SetRole", [last], member="A", role="member")
    ra = mk("A", "A2", "Remove", [last], member="C")
    ro = mk("O", "O1", "Remove", [dm, ra], member="C")
    out = show(ops + [dm, ra, ro], [("undecided=standing", DTEXT),
                                     ("undecided=void", replace(DTEXT, undecided="void")),
                                     ("final", FINAL)])
    assert "C" in out["undecided=standing"][0].roles
    assert "C" not in out["undecided=void"][0].roles
    assert "C" not in out["final"][0].roles


@case
def later_rank_ancestor_counted_void():
    """The other reading fails with no conflict at all: admin A adds Z, and the
    owner then makes Z an admin. Counting the unwalked Add as void, Z is no
    member in the owner's ancestors and the promotion has no right."""
    ops, last = chain(*add("A"), *admin("A"))
    az = mk("A", "A1", "Add", [last], member="Z")
    pz = mk("O", "O1", "SetRole", [az], member="Z", role="admin")
    out = show(ops + [az, pz], [("undecided=standing", DTEXT),
                                 ("undecided=void", replace(DTEXT, undecided="void"))])
    assert out["undecided=standing"][0].roles["Z"] == "admin"
    assert out["undecided=void"][0].roles["Z"] == "member"


@case
def void_add_revived_by_promotion():
    """Both holes together, with step 6. The owner's O2 demotes admin A; A,
    not seeing it, adds Z; the owner's O1, having seen the Add but not the
    demotion, makes Z an admin. Walk: O1's SetRole (rank 1) counts A's unwalked
    Add as standing, so it stands; A's Add (rank 2) is then void. Step 6: the
    Add has no effect, and the SetRole "counts as an Add": Z is in, as admin,
    by an Add that is void."""
    ops, last = chain(*add("A"), *admin("A"))
    dm = mk("O", "O2", "SetRole", [last], member="A", role="member")
    az = mk("A", "A1", "Add", [last], member="Z")
    pz = mk("O", "O1", "SetRole", [az], member="Z", role="admin")
    out = show(ops + [dm, az, pz], [("text", DTEXT), ("final", FINAL),
                                     ("setrole_add=both", replace(DTEXT, setrole_add="both"))])
    assert out["text"][0].roles.get("Z") == "admin"
    assert "Z" not in out["final"][0].roles


# --------------------------------------------------------------------------
# Step 6: "A SetRole to admin counts as an Add too"

@case
def left_member_promoted_back():
    """C leaves while the owner makes C an admin. The Leave stands (rank 0);
    the SetRole is no Add in step 4's table, so nothing voids it; step 6 applies
    the Leave, then the SetRole "counts as an Add": C is back, as admin, against
    its own Leave, when the Leave sorts first; out, when it sorts second."""
    def build(n):
        ops, last = chain(*add("C"))
        lv = mk("C", "C2", "Leave", [last], nonce=n)
        pr = mk("O", "O1", "SetRole", [last], member="C", role="admin")
        return ops + [lv, pr]
    res = {}
    for want in (True, False):
        ops = flip(build, lambda o, w=want: before(o, o[-2], o[-1]) == w)
        print(f"-- the Leave sorts {'first' if want else 'second'}")
        out = show(ops, [("in step 6 (text)", DTEXT),
                         ("in step 4 too", replace(DTEXT, setrole_add="both"))])
        res[want] = out["in step 6 (text)"][0].roles.get("C")
        assert "C" not in out["in step 4 too"][0].roles
    assert res == {True: "admin", False: None}


@case
def owner_removal_undone_by_admin_promotion():
    """The owner removes X while admin A promotes X. "The owner's word on a
    person stands above an admin's" covers an owner's op that *sets the role*;
    a Remove does not, so both stand. If the Remove sorts first, step 6 lets the
    promotion add X back as admin; if the SetRole sorts first, X is removed.
    The hash decides whether the owner's removal holds."""
    res = {}
    for want in (True, False):
        def build(n):
            ops, last = chain(*add("A", "X"), *admin("A"))
            rm = mk("O", "O1", "Remove", [last], member="X")
            pr = mk("A", "A1", "SetRole", [last], nonce=n, member="X", role="admin")
            return ops + [rm, pr]
        ops = flip(build, lambda o, w=want: before(o, o[-2], o[-1]) == w)
        print(f"-- the Remove sorts {'first' if want else 'second'}")
        out = show(ops, [("text", DTEXT), ("in step 4 too", replace(DTEXT, setrole_add="both"))])
        res[want] = "X" in out["text"][0].roles
        assert "X" not in out["in step 4 too"][0].roles
    assert res == {True: True, False: False}


@case
def one_admin_two_devices():
    """Admin A promotes D from one device and removes D from the other, at the
    same moment. Both stand; the order decides. Here the promotion sorts first:
    an admin has removed an admin. Sorted the other way, step 6 adds D back."""
    ops, last = chain(*add("A", "D"), *admin("A"))
    pr = mk("A", "A1", "SetRole", [last], member="D", role="admin")
    x = mk("A", "A2", "SetProfile", [last], picture="y")
    rm = mk("A", "A2", "Remove", [x], member="D")
    out = show(ops + [pr, x, rm], [("text", DTEXT)])
    assert out["text"][0].flags


@case
def setrole_member_condition_is_empty():
    """"if the target was a member for its author": a SetRole to admin needs
    its target to be a member with the role member, in its author's state, or
    it has no right. So the condition holds for every promotion that stands,
    under both readings of "member": every promotion is an Add. Shown: the
    readings give the same state for a promotion after a concurrent Remove."""
    ops, last = chain(*add("A", "X"), *admin("A"))
    rm = mk("O", "O1", "Remove", [last], member="X")
    pr = mk("A", "A1", "SetRole", [last], member="X", role="admin")
    a = run(ops + [rm, pr])[0].key()
    b = run(ops + [rm, pr], replace(DTEXT, setrole_member="role"))[0].key()
    print(f"  same state under both readings: {a == b}")
    assert a == b


# --------------------------------------------------------------------------
# §6.6: transfers

@case
def unaccepted_transfer_voids():
    """The owner's O2 transfers to A, which A never accepts; O1 at the same
    moment mutes admin A (owner-only). Row "is the author's own TransferOwner"
    voids the Mute, though ownership never moved and O is owner throughout."""
    ops, last = chain(*add("A"), *admin("A"))
    t = mk("O", "O2", "TransferOwner", [last], to="A")
    m = mk("O", "O1", "Mute", [last], member="A", cutoff=0)
    out = show(ops + [t, m], [("text", DTEXT),
                               ("only accepted ones void", replace(DTEXT, unaccepted_voids=False))])
    assert out["text"][0].owner == "O" and "A" not in out["text"][0].muted
    assert "A" in out["only accepted ones void"][0].muted


@case
def second_transfer_before_accept():
    """Ownership moves at the Accept. Until then the old owner is owner in its
    own later ops, which are no longer concurrent with its transfer, so the row
    does not void them. O transfers to Y, then (seeing that) to Z; both accept.
    §6.6 settles "two transfers by one owner" with Seen, but these two are not
    concurrent: is that a pair? If not, both stand, and the first Accept in
    the order wins; whether a later Accept still moves ownership once its
    transfer's author is no longer owner is not said either (the model: no)."""
    ops, last = chain(*add("Y", "Z"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="Y")
    t2 = mk("O", "O1", "TransferOwner", [t1], to="Z")
    a1 = mk("Y", "Y1", "Accept", [t1], transfer=t1.h)
    a2 = mk("Z", "Z1", "Accept", [t2], transfer=t2.h)
    sz = mk("Z", "Z1", "Seen", [t2], nonce=1, transfer=t2.h)
    out = show(ops + [t1, t2, a1, a2, sz], [("concurrent pairs only", DTEXT),
                                            ("any two", replace(DTEXT, seen_pairs="any"))])
    assert out["concurrent pairs only"][0].owner == "Y"
    assert out["any two"][0].owner == "Z"


@case
def seen_tie():
    """Two transfers from the owner's two devices, one Seen each: "the one
    with more of them stands" does not say what a tie gives."""
    ops, last = chain(*add("Y", "Z"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="Y")
    t2 = mk("O", "O2", "TransferOwner", [last], to="Z")
    s1 = mk("Y", "Y1", "Seen", [t1], transfer=t1.h)
    s2 = mk("Z", "Z1", "Seen", [t2], transfer=t2.h)
    a1 = mk("Y", "Y1", "Accept", [s1], transfer=t1.h)
    a2 = mk("Z", "Z1", "Accept", [s2], transfer=t2.h)
    out = show(ops + [t1, t2, s1, s2, a1, a2], [("tie: lower hash", DTEXT),
                                                 ("tie: neither", replace(DTEXT, seen_tie="none"))])
    assert out["tie: lower hash"][0].owner in ("Y", "Z")
    assert out["tie: neither"][0].owner == "O"


@case
def transfer_sets_role():
    """Admin A mutes D while the owner transfers to D, and D accepts. Does a
    TransferOwner "set the role of the same target" (row: the owner's word
    above an admin's)? If not, the admin's Mute stands and voids D's Accept
    (row "mutes its author"): an admin can stop a transfer by muting its
    target at the same moment."""
    ops, last = chain(*add("A", "D"), *admin("A"))
    m = mk("A", "A1", "Mute", [last], member="D", cutoff=0)
    t = mk("O", "O2", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    out = show(ops + [m, t, acc], [("no", DTEXT), ("yes", replace(DTEXT, transfer_sets_role=True))])
    assert out["no"][0].owner == "O" and "D" in out["no"][0].muted
    assert out["yes"][0].owner == "D" and "D" not in out["yes"][0].muted


# --------------------------------------------------------------------------
# Step 6: "Of two SetProfile or SetPolicy the later one counts"

@case
def later_one_counts_by_op():
    """Same as on the old text: by operation, read-only is lost to a
    concurrent add_members change. And `send` against a concurrent `send`:
    the later counts, so the looser can win; only Mute against Unmute has a
    row (the Mute wins)."""
    def build(n):
        ops, last = chain(*add("A", "C"), *admin("A"))
        ro = mk("O", "O1", "SetPolicy", [last], send="admins_only")
        am = mk("A", "A1", "SetPolicy", [last], nonce=n, add_members="all")
        return ops + [ro, am]
    ops = flip(build, lambda o: before(o, o[-2], o[-1]))
    out = show(ops, [("by op (text)", DTEXT), ("by field", replace(DTEXT, fields="fieldwise"))])
    assert out["by op (text)"][0].policy["send"] == "all"
    assert out["by field"][0].policy["send"] == "admins_only"
    # Mute against Unmute: the Mute wins whatever the order
    for n in range(2):
        ops, last = chain(*add("A", "C"), *admin("A"))
        m1 = mk("O", "O1", "Mute", [last], member="C", cutoff=3)
        un = mk("A", "A1", "Unmute", [m1], nonce=n, member="C")
        m2 = mk("O", "O2", "Mute", [m1], member="C", cutoff=6)
        assert "C" in run(ops + [m1, un, m2])[0].muted
    print("  Mute against a concurrent Unmute: muted, in either order")


@case
def devices_revoke_each_other():
    """Two devices of one account revoke each other at the same moment. Both
    are rank 0; the walk takes the one with the smaller (depth, hash) and voids
    the other (its device is revoked by one that stands). Older parents win
    again. (A revocation needs the account key, so the passphrase, M5a.)"""
    ops, last = chain(*add("D"))
    later = mk("O", "O1", "SetProfile", [last], name="later")
    r1 = mk("D", "D1", "Devices", [last], revoke="D2")
    r2 = mk("D", "D2", "Devices", [later], revoke="D1")
    out = show(ops + [later, r1, r2], [("pass", DTEXT), ("final", FINAL)])
    S = out["pass"][0]
    assert S.revoked == {"D2"}
    assert out["final"][1] == 2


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
