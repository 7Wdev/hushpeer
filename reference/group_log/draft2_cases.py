"""Cases for the second draft's §6.3 (draft2.py): H1 to H10 of §6.4 as I read their one-line
descriptions, and the cases I tried to break it with.

    python draft2_cases.py [name ...]
"""
from __future__ import annotations

import sys
from dataclasses import replace

import draft2 as D2
from draft2 import TEXT
V2 = replace(TEXT, rules="v2")
from draft_cases import add, admin, chain
from model import Log, mk

CASES = {}


def case(f):
    CASES[f.__name__] = f
    return f


def describe(S):
    roles = " ".join(f"{a}:{r[0]}" for a, r in sorted(S.roles.items()))
    extra = []
    if S.muted:
        extra.append("muted=" + ",".join(sorted(S.muted)))
    pol = {k: v for k, v in S.policy.items() if D2.DEFAULT_POLICY[k] != v}
    if pol:
        extra.append("policy=" + ",".join(f"{k}:{v}" for k, v in sorted(pol.items())))
    prof = {k: v for k, v in S.profile.items() if k != "name" or v != "g"}
    if prof:
        extra.append("profile=" + ",".join(f"{k}:{v}" for k, v in sorted(prof.items())))
    if S.owner not in S.roles:
        extra.append("BREACH: owner not in")
    return f"owner={S.owner} [{roles}] " + " ".join(extra)


def run(ops, cfg=TEXT, arrival=None, quiet=False):
    states, g = D2.outcome(ops, cfg, arrival)
    if not quiet:
        if not states:
            print("    no solution")
        for i, (S, st) in enumerate(states):
            why = g.why_void(st)
            void = ", ".join(f"{g.log.ops[h].short()} ({w})" for h, w in why.items()) or "-"
            print(f"    #{i + 1} {describe(S)}  reigns={g.owners}\n       void: {void}")
    return states, g


def one(ops, cfg=TEXT, arrival=None, quiet=False):
    states, g = run(ops, cfg, arrival, quiet)
    assert len(states) == 1, f"{len(states)} states"
    return states[0][0], states[0][1], g


def by_arrival(ops, *firsts):
    """An arrival order (a linear extension) in which `firsts` come as early as they can."""
    L = Log(ops)
    pref = {o.h: i for i, o in enumerate(firsts)}
    done, out = set(), []
    while len(out) < len(L.order):
        ready = [h for h in L.order if h not in done and all(p in done for p in L.ops[h].preds)]
        # an op that leads to a preferred one goes first
        def rank(h):
            best = min((pref[f] for f in pref if f == h or h in L.anc[f]), default=10 ** 6)
            return (best, L.pos[h])
        h = min(ready, key=rank)
        done.add(h)
        out.append(h)
    return out


# --------------------------------------------------------------------------------------------
# §6.4's histories, under the second draft

@case
def H1():
    """O1 removes admin A; beside it O2 gives the group to D, whom A had added; D accepts. §6.3: D
    is the owner."""
    ops, last = chain(*add("A"), *admin("A"))
    ad = mk("A", "A1", "Add", [last], member="D")
    rm = mk("O", "O1", "Remove", [last], member="A")
    t = mk("O", "O2", "TransferOwner", [ad], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    S, st, g = one(ops + [ad, rm, t, acc])
    assert S.owner == "D"


@case
def H2():
    """O gives the group to D, D gives it back. §6.3: O is the owner and acts."""
    ops, last = chain(*add("D"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    t2 = mk("D", "D1", "TransferOwner", [a1], to="O")
    a2 = mk("O", "O1", "Accept", [t2], transfer=t2.h)
    act = mk("O", "O1", "Add", [a2], member="Z")
    S, st, g = one(ops + [t1, a1, t2, a2, act])
    assert S.owner == "O" and st[act.h] and "Z" in S.roles and S.roles["D"] == "admin"


@case
def H3():
    """O offers the group to D, then to E, who accepts. Much later D accepts the old offer, also
    after E has removed D. §6.3: E stays."""
    ops, last = chain(*add("D", "E"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    t2 = mk("O", "O1", "TransferOwner", [t1], to="E")
    a2 = mk("E", "E1", "Accept", [t2], transfer=t2.h)
    rmd = mk("E", "E1", "Remove", [a2], member="D")
    a1 = mk("D", "D1", "Accept", [rmd], transfer=t1.h)
    a1b = mk("D", "D1", "Accept", [t1], transfer=t1.h, nonce=1)
    for name, extra in (("after E's Remove(D)", [a1]), ("old parents", [a1b])):
        print(f"  D's Accept, {name}:")
        hist = ops + [t1, t2, a2, rmd] + extra
        S, st, g = one(hist, arrival=by_arrival(hist, a2))
        assert S.owner == "E" and "D" not in S.roles
    # the arrival order matters if D's old-parent Accept comes first
    hist = ops + [t1, t2, a2, rmd, a1b]
    print("  D's old-parent Accept got first:")
    S, st, g = one(hist, arrival=by_arrival(hist, a1b))
    print(f"    (owner {S.owner}: two offers of one reign, both accepted, §6.6)")


@case
def H4():
    """O gave the group to D, who removed O. O revokes the phone that made the offer, dated back.
    §6.3: D stays."""
    ops, last = chain(("Devices", dict(mv=1)), *add("D"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    rm = mk("D", "D1", "Remove", [acc], member="O")
    rev = mk("O", "O2", "Devices", [last], revoke="O1", mv=2)
    oact = mk("O", "O2", "Remove", [rev], member="D")         # and acts as the owner, dated back
    S, st, g = one(ops + [t, acc, rm, rev, oact])
    assert S.owner == "D" and "O" not in S.roles and not st[oact.h]


@case
def H4b():
    """O to D to E. D leaves, dated back to before the Accept. §6.3: E stays."""
    ops, last = chain(*add("D", "E"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    t2 = mk("D", "D1", "TransferOwner", [a1], to="E")
    a2 = mk("E", "E1", "Accept", [t2], transfer=t2.h)
    lv = mk("D", "D2", "Leave", [t1])
    S, st, g = one(ops + [t1, a1, t2, a2, lv])
    assert S.owner == "E"


@case
def H5():
    """The new owner demotes the old one, or removes them and somebody adds them again. §6.3: a
    member."""
    ops, last = chain(*add("D"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    dem = mk("D", "D1", "SetRole", [acc], member="O", role="member")
    S, st, g = one(ops + [t, acc, dem])
    assert S.roles["O"] == "member"
    rm = mk("D", "D1", "Remove", [acc], member="O")
    back = mk("D", "D1", "Add", [rm], member="O")
    S, st, g = one(ops + [t, acc, rm, back])
    assert S.roles["O"] == "member"


@case
def H6():
    """Admin A removed V and added Y, and is then removed. A revokes a device, or leaves, dated
    back. §6.3: nothing changes."""
    ops, last = chain(("Devices", dict(mv=1)), *add("A", "V"), *admin("A"))
    rv = mk("A", "A1", "Remove", [last], member="V")
    ay = mk("A", "A1", "Add", [rv], member="Y")
    rma = mk("O", "O1", "Remove", [ay], member="A")
    base = ops + [rv, ay, rma]
    S0, _, _ = one(base)
    rev = mk("A", "A2", "Devices", [last], revoke="A1", mv=2)
    lv = mk("A", "A2", "Leave", [last])
    for name, extra in (("revocation", rev), ("Leave", lv)):
        print(f"  {name} dated back:")
        S, st, g = one(base + [extra])
        assert S.key() == S0.key(), name


@case
def H7():
    """Somebody who is muted becomes the owner. §6.3: not muted."""
    ops, last = chain(*add("X"), ("Mute", dict(member="X")))
    t = mk("O", "O1", "TransferOwner", [last], to="X")
    acc = mk("X", "X1", "Accept", [t], transfer=t.h)
    S, st, g = one(ops + [t, acc])
    assert S.owner == "X" and not S.muted


@case
def H8():
    """X is muted; admin A removes X while the owner promotes X. §6.3: X is a muted admin."""
    ops, last = chain(*add("A", "X"), *admin("A"), ("Mute", dict(member="X")))
    rm = mk("A", "A1", "Remove", [last], member="X")
    pr = mk("O", "O1", "SetRole", [last], member="X", role="admin")
    S, st, g = one(ops + [rm, pr])
    assert S.roles["X"] == "admin" and "X" in S.muted


@case
def H9():
    """D was removed once, while adding Z. Years later D becomes the owner. §6.3: Z stays out."""
    ops, last = chain(*add("D"), *admin("D"))
    az = mk("D", "D1", "Add", [last], member="Z")
    rm = mk("O", "O1", "Remove", [last], member="D")
    back = mk("O", "O1", "Add", [rm, az], member="D")
    t = mk("O", "O1", "TransferOwner", [back], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    S, st, g = one(ops + [az, rm, back, t, acc])
    assert S.owner == "D" and "Z" not in S.roles


@case
def H10():
    """O's two devices promote and remove X and Y; two members add them again; X and Y remove
    these two members. §6.3: one outcome, X and Y members who can't remove anybody."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("M", "N", "X", "Y"))
    px = mk("O", "O1", "SetRole", [last], member="X", role="admin")
    rx = mk("O", "O2", "Remove", [last], member="X")
    py = mk("O", "O1", "SetRole", [px], member="Y", role="admin")
    ry = mk("O", "O2", "Remove", [rx], member="Y")
    mx = mk("M", "M1", "Add", [py, ry], member="X")
    ny = mk("N", "N1", "Add", [py, ry], member="Y")
    xr = mk("X", "X1", "Remove", [mx], member="N")
    yr = mk("Y", "Y1", "Remove", [ny], member="M")
    S, st, g = one(ops + [px, rx, py, ry, mx, ny, xr, yr])
    assert S.roles.get("X") == "member" and S.roles.get("Y") == "member"
    assert not st[xr.h] and not st[yr.h]


@case
def withdraw():
    """§6.4: to withdraw an open offer the owner offers the group to themself and accepts."""
    ops, last = chain(*add("D"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    rm = mk("O", "O1", "Remove", [t], member="D")
    ts = mk("O", "O1", "TransferOwner", [t], to="O")
    acs = mk("O", "O1", "Accept", [ts], transfer=ts.h)
    rm2 = mk("O", "O1", "Remove", [acs], member="D")
    late = mk("D", "D1", "Accept", [t], transfer=t.h)
    print("  not withdrawn: D accepts after being removed")
    S, st, g = one(ops + [t, rm, late])
    assert S.owner == "D"
    print("  withdrawn first, D's Accept beside it, got after O's own")
    hist = ops + [t, ts, acs, rm2, late]
    S, st, g = one(hist, arrival=by_arrival(hist, acs))
    assert S.owner == "O" and "D" not in S.roles


# --------------------------------------------------------------------------------------------
# What I found: each case shows the behaviour that the report describes

@case
def revoked_device_offers():
    """Rules 1 and 2: an offer from a device revoked *before* it (the offer has seen the
    revocation) still ends the reign. Only the passphrase of §6.6 stands in the way."""
    ops, last = chain(("Devices", dict(mv=1)), *add("A", "T"))
    rev = mk("O", "O2", "Devices", [last], revoke="O1", mv=2)
    t = mk("O", "O1", "TransferOwner", [rev], to="T")          # O1 has seen its own revocation
    acc = mk("T", "T1", "Accept", [t], transfer=t.h)
    S, st, g = one(ops + [rev, t, acc], V2)
    assert S.owner == "T"
    print("  fifth draft:")
    S, st, g = one(ops + [rev, t, acc])
    assert S.owner == "O"


@case
def two_offers_one_account():
    """Rule 1: the owner taps "transfer to D" on both devices, D accepts on both. Both offers name
    D, so the owner is D either way, but the start differs, and with it which of D's operations
    are the owner's: the state depends on which Accept came first."""
    ops, last = chain(*add("D", "X", "Y"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    t2 = mk("O", "O2", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    a2 = mk("D", "D2", "Accept", [t2], transfer=t2.h)
    r1 = mk("D", "D1", "Remove", [a1], member="X")
    r2 = mk("D", "D2", "Remove", [a2], member="Y")
    hist = ops + [t1, t2, a1, a2, r1, r2]
    print("  D1's Accept got first:")
    S1, _, _ = one(hist, V2, arrival=by_arrival(hist, a1))
    print("  D2's Accept got first:")
    S2, _, _ = one(hist, V2, arrival=by_arrival(hist, a2))
    assert S1.owner == S2.owner == "D" and S1.key() != S2.key()
    print("  fifth draft, either order:")
    T1, _, _ = one(hist, arrival=by_arrival(hist, a1))
    T2, _, _ = one(hist, arrival=by_arrival(hist, a2), quiet=True)
    assert T1.key() == T2.key()


@case
def counts_began():
    """counts, third exception (a reign that X began), the one history where it decides: admin A
    removes D beside D's Accept; D's other device adds Z beside A's Remove (members may add)."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("A", "D"), *admin("A"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    rm = mk("A", "A1", "Remove", [t], member="D")
    dz = mk("D", "D2", "Add", [t], member="Z")
    S, st, g = one(ops + [t, acc, rm, dz])
    assert S.owner == "D" and "Z" in S.roles


@case
def full_by_dated_back_add():
    """6(g) with GROUP_MAX_MEMBERS = 3: N has been in for long; member M adds Z with old parents,
    so Z's Add has a smaller depth than N's, and N is out. A member evicts another."""
    cfg = replace(V2, max_members=3)
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("M"))
    m_add = last
    filler = []
    p = last
    for i in range(4):
        p = mk("O", "O1", "SetProfile", [p], name=f"n{i}")
        filler.append(p)
    n_add = mk("O", "O1", "Add", [p], member="N")
    print("  before:")
    S0, _, _ = one(ops + filler + [n_add], cfg)
    z = mk("M", "M1", "Add", [m_add], member="Z")
    print("  after M's Add(Z) with old parents:")
    S, st, g = one(ops + filler + [n_add, z], cfg)
    assert "N" in S0.roles and "N" not in S.roles and "Z" in S.roles
    print("  fifth draft (an owner's Add before a member's):")
    S5, _, _ = one(ops + filler + [n_add, z], replace(TEXT, max_members=3))
    assert "N" in S5.roles and "Z" not in S5.roles


@case
def full_old_owner_member():
    """6(g): an owner of before, demoted, is in by 6(b)'s start and has no Add or promotion
    after the end of their reign: the text gives no place in the order for them."""
    cfg = replace(TEXT, max_members=3)
    ops, last = chain(*add("D", "M"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    dem = mk("D", "D1", "SetRole", [acc], member="O", role="member")
    n = mk("D", "D1", "Add", [dem], member="N")
    S, st, g = one(ops + [t, acc, dem, n], cfg)
    print("  (the model puts O last; first would keep O and drop M or N)")


@case
def above_next():
    """5(d) "comes from a level above (1 is above 2, 2 above 3)": the owner removes member M
    beside M's Add(Z). Read as any higher level, the Add is void; as the next level only, it
    stands."""
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("M"))
    rm = mk("O", "O1", "Remove", [last], member="M")
    z = mk("M", "M1", "Add", [last], member="Z")
    S1, _, _ = one(ops + [rm, z])
    S2, _, _ = one(ops + [rm, z], replace(TEXT, above="next"))
    assert "Z" not in S1.roles and "Z" in S2.roles


@case
def owner_leave_in_5b():
    """Rule 2 "a Leave written by the owner of its reign has no effect": also in 5(b)? O leaves
    while owner (a changed app); O gives the group to D; O, now an admin, adds Z beside its old
    Leave."""
    ops, last = chain(*add("D"))
    lv = mk("O", "O2", "Leave", [last])
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    z = mk("O", "O1", "Add", [acc], member="Z")
    S1, _, _ = one(ops + [lv, t, acc, z])
    S2, _, _ = one(ops + [lv, t, acc, z], replace(TEXT, owner_leave="state"))
    assert "Z" in S1.roles and "Z" not in S2.roles


@case
def in_its_reign_only():
    """Rule 3 "from the standing operations that it has seen, in its reign": read as "only those
    of its reign", an admin made in the reign before is no admin after a transfer."""
    ops, last = chain(*add("A", "M"), *admin("A"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    rm = mk("A", "A1", "Remove", [acc], member="M")
    S1, _, _ = one(ops + [t, acc, rm])
    S2, _, _ = one(ops + [t, acc, rm], replace(TEXT, in_its_reign="only"))
    assert "M" not in S1.roles and "M" in S2.roles


@case
def drop_l1_any():
    """6(c) "Drop those of level 2 that have one of level 1 beside them": one of level 1 about X,
    or any? Admin A removes M while the owner renames the group."""
    ops, last = chain(*add("A", "M"), *admin("A"))
    rm = mk("A", "A1", "Remove", [last], member="M")
    nm = mk("O", "O1", "SetProfile", [last], name="new")
    S1, _, _ = one(ops + [rm, nm])
    S2, _, _ = one(ops + [rm, nm], replace(TEXT, drop_l1="any"))
    assert "M" not in S1.roles and "M" in S2.roles


@case
def leave_beside_own_accept():
    """6(b): D leaves on D2 while D1 accepts the group. While D is the owner that is 6(a); once D
    has given the group on, only what has seen the end of D's reign counts, and the Leave is
    lost: D, who left, is an admin."""
    ops, last = chain(*add("D", "E"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    lv = mk("D", "D2", "Leave", [t1])
    t2 = mk("D", "D1", "TransferOwner", [a1], to="E")
    a2 = mk("E", "E1", "Accept", [t2], transfer=t2.h)
    S, st, g = one(ops + [t1, a1, lv, t2, a2])
    assert S.owner == "E" and S.roles["D"] == "admin"


@case
def open_offer_undoes_removals():
    """5(c) with an open offer: O offers the group to D and goes on running it; O removes admin X,
    whose Remove(V) and Add(Y) beside it were void. Much later D accepts: O's Remove(X) is void
    by 5(c), so X is back as an admin, V out and Y in."""
    ops, last = chain(*add("D", "X", "V"), *admin("X"))
    t = mk("O", "O1", "TransferOwner", [last], to="D")
    xv = mk("X", "X1", "Remove", [t], member="V")
    xy = mk("X", "X1", "Add", [xv], member="Y")
    rx = mk("O", "O1", "Remove", [t], member="X")
    later = mk("O", "O1", "SetProfile", [rx, xy], name="months later")
    print("  before D accepts:")
    S0, _, _ = one(ops + [t, xv, xy, rx, later])
    acc = mk("D", "D1", "Accept", [later], transfer=t.h)
    print("  D accepts the old offer:")
    S, st, g = one(ops + [t, xv, xy, rx, later, acc])
    assert "X" not in S0.roles and S.roles.get("X") == "admin" and "Y" in S.roles and "V" not in S.roles


@case
def role_and_mute_beside_remove():
    """6(e) against 6(f): O1 promotes X and mutes Y while O2 removes both; O adds both again. The
    promotion beside the Remove is lost (X a member), the Mute beside it stays (Y muted)."""
    ops, last = chain(*add("X", "Y"))
    px = mk("O", "O1", "SetRole", [last], member="X", role="admin")
    my = mk("O", "O1", "Mute", [px], member="Y")
    rx = mk("O", "O2", "Remove", [last], member="X")
    ry = mk("O", "O2", "Remove", [rx], member="Y")
    bx = mk("O", "O1", "Add", [my, ry], member="X")
    by = mk("O", "O1", "Add", [bx], member="Y")
    S, st, g = one(ops + [px, my, rx, ry, bx, by])
    assert S.roles["X"] == "member" and "Y" in S.muted


# --------------------------------------------------------------------------------------------
# The fifth draft's rule 1 (a7652e39)

@case
def v5_second_offer_dated_back():
    """Fifth draft, rule 1: O gives the group to D (T1), then removes X too late (after T1). D gives
    it on to E. Then O and D, both owners of before, slip in a second offer to D, dated back after
    O's Remove(X), and D accepts it: it would be a start of D's reign whose offer has seen the
    Remove. Pruned, since D's ending offer hasn't seen it: X stays in. With every start's offer
    counting ("ending=all"), X would be out."""
    ops, last = chain(*add("D", "E", "X"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    rx = mk("O", "O1", "Remove", [t1], member="X")             # too late: after the offer
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    t2 = mk("D", "D1", "TransferOwner", [a1], to="E")
    a2 = mk("E", "E1", "Accept", [t2], transfer=t2.h)
    base = ops + [t1, rx, a1, t2, a2]
    S0, _, _ = one(base, quiet=True)
    t1b = mk("O", "O2", "TransferOwner", [rx], to="D")          # dated back, has seen the Remove
    a1b = mk("D", "D2", "Accept", [t1b], transfer=t1b.h)
    hist = base + [t1b, a1b]
    arr = Log(base).order + [t1b.h, a1b.h]
    print("  fifth draft:")
    S, st, g = one(hist, arrival=arr)
    print("  with every start's offer as an ending offer:")
    S2, _, _ = one(hist, replace(TEXT, ending="all"), arrival=arr)
    assert "X" in S0.roles and S.key() == S0.key() and "X" not in S2.roles


@case
def v5_pruned_honest_start():
    """Fifth draft, the honest cost of pruning: O1 and O2 both offer the group to D, D1 and D2
    accept. D2, which hasn't heard of D1's Accept, removes Y as the owner. D1 gives the group to E
    before it has heard of anything of D2's. While D owns the group Y is out; once D's reign ends,
    D2's start is pruned, its Remove is a member's, and Y is back."""
    ops, last = chain(*add("D", "E", "Y"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="D")
    t2 = mk("O", "O2", "TransferOwner", [last], to="D")
    a1 = mk("D", "D1", "Accept", [t1], transfer=t1.h)
    a2 = mk("D", "D2", "Accept", [t2], transfer=t2.h)
    ry = mk("D", "D2", "Remove", [a2], member="Y")
    print("  while D owns it:")
    S0, _, _ = one(ops + [t1, t2, a1, a2, ry])
    te = mk("D", "D1", "TransferOwner", [a1], to="E")
    ae = mk("E", "E1", "Accept", [te], transfer=te.h)
    print("  after D1 gives it to E:")
    S, st, g = one(ops + [t1, t2, a1, a2, ry, te, ae])
    assert "Y" not in S0.roles and "Y" in S.roles and not st[ry.h]


def _round(people):
    """O1 offers the group to people[0]; beside the offer O2 removes Y, too late. D's offer has
    seen that Remove. Then the group goes on round `people`."""
    ops, last = chain(*add("D", "E", "Y"))
    t = mk("O", "O1", "TransferOwner", [last], to=people[0])
    late = mk("O", "O2", "Remove", [last], member="Y")
    ops += [t, late]
    cur = t
    for i, who in enumerate(people):
        a = mk(who, who + "1", "Accept", [cur], transfer=cur.h)
        ops.append(a)
        if i + 1 < len(people):
            cur = mk(who, who + "1", "TransferOwner", [a] + ([late] if i == 0 else []), to=people[i + 1])
            ops.append(cur)
    return ops, late


@case
def v8_prune_back_four_hands():
    """Eighth draft, rule 1: O -> D -> O -> D -> O, and O2's Remove of Y beside the first offer.
    D's second Accept is good for reign 1 as well (its offer by O has seen Create). Pruned from
    the last reign back, reign 1 keeps only the first, so O2's Remove is void and Y in. Pruned
    reign by reign, as my model did before, it stands."""
    ops, late = _round(["D", "O", "D", "O"])
    S, st, g = one(ops)
    assert "Y" in S.roles and not st[late.h] and S.owner == "O"
    S2, st2, _ = one(ops, replace(TEXT, prune="forward"), quiet=True)
    assert "Y" not in S2.roles and st2[late.h]


@case
def v8_prune_back_five_hands():
    """Eighth draft, rule 1: O -> D -> E -> O -> D -> E, as the other side reported it."""
    ops, late = _round(["D", "E", "O", "D", "E"])
    S, st, g = one(ops)
    assert "Y" in S.roles and not st[late.h] and S.owner == "E"
    S2, st2, _ = one(ops, replace(TEXT, prune="forward"), quiet=True)
    assert "Y" not in S2.roles and st2[late.h]


def main():
    names = sys.argv[1:] or list(CASES)
    fails = 0
    for n in names:
        f = CASES[n]
        print(f"\n== {n}: {' '.join(f.__doc__.split())}")
        try:
            f()
        except AssertionError as e:
            fails += 1
            print(f"  FAILED {e!r}")
        sys.stdout.flush()
    print(f"\n{len(names)} cases, {fails} failures")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
