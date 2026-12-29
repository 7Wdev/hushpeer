"""The shortest histories for each open spot, with what each reading gives.

    python cases.py            print every case
    python cases.py <name>     print one

Each case asserts what it shows, so a run is also the model's test.
Accounts: O is the owner (devices O1, O2); A, B, C, X, Y, Z are other accounts.
"""
from __future__ import annotations

import sys
from dataclasses import replace

import model as M
from model import Log, Resolver, TEXT, PROPOSED, mk, Msg, visible

CASES = {}


def case(f):
    CASES[f.__name__] = f
    return f


def run(ops, cfg):
    M.Resolver._local_cache.clear()
    log = Log(ops)
    r = Resolver(log, cfg, limit=4)
    sols = r.solutions()
    states = []
    for s in sols:
        st = dict(s)
        states.append((r.fold([h for h in log.order if st[h]], st), st))
    return log, r, states


def show(title, ops, readings):
    log = Log(ops)
    print(log.show())
    out = {}
    for name, cfg in readings:
        _, r, states = run(ops, cfg)
        out[name] = states
        if not states:
            print(f"  {name:22} no solution")
        for i, (S, st) in enumerate(states):
            rej = ",".join(log.label(h) for h in log.order if not st[h]) or "-"
            tag = f"{name} #{i + 1}" if len(states) > 1 else name
            print(f"  {tag:22} rejected[{rej}] {describe(S)}")
    return out


def describe(S):
    roles = " ".join(f"{a}:{r[0]}" for a, r in sorted(S.roles.items()))
    extra = []
    if S.muted:
        extra.append("muted=" + ",".join(sorted(S.muted)))
    pol = {k: v for k, v in S.policy.items() if k != "cutoffs"}
    extra.append("policy=" + ",".join(f"{k}:{v}" for k, v in sorted(pol.items())))
    extra.append("profile=" + ",".join(f"{k}:{v}" for k, v in sorted(S.profile.items())))
    if S.flags:
        extra.append("BREACH: " + "; ".join(S.flags))
    return f"owner={S.owner} [{roles}] " + " ".join(extra)


def one(ops, cfg):
    _, _, states = run(ops, cfg)
    assert len(states) == 1, len(states)
    return states[0][0]


def chain(*steps):
    """Sequential ops by O1 after a Create; returns the list and the last op."""
    ops = [mk("O", "O1", "Create", name="g")]
    for kind, args in steps:
        ops.append(mk("O", "O1", kind, [ops[-1]], **args))
    return ops, ops[-1]


def add(*members):
    return [("Add", dict(member=m)) for m in members]


def flip(build, want, tries=200):
    """Search nonces until `want(ops)` holds: picks which of two equal-depth ops
    sorts first, so both outcomes of a hash tie can be shown."""
    for n in range(tries):
        ops = build(n)
        if want(ops):
            return ops
    raise AssertionError("no nonce found")


def before(ops, a, b):
    log = Log(ops)
    return log.pos[a.h] < log.pos[b.h]


# --------------------------------------------------------------------------
# 1. The tie rule: HLD §10.1 against ALGORITHMS §13

@case
def tie_equal_depth():
    """Two concurrent SetProfile(name) at the same depth: A takes the higher
    hash, B the lower. They always disagree."""
    g = mk("O", "O1", "Create", name="g")
    x = mk("O", "O1", "SetProfile", [g], name="x")
    y = mk("O", "O2", "SetProfile", [g], name="y")
    ops = [g, x, y]
    out = show("tie", ops, [("A later", TEXT), ("B lower_hash", replace(TEXT, tie="lower_hash"))])
    a, b = out["A later"][0][0].profile["name"], out["B lower_hash"][0][0].profile["name"]
    assert a != b
    hi = "x" if x.h > y.h else "y"
    assert a == hi


@case
def tie_unequal_depth():
    """The deeper op wins under A whatever the hashes; under B the lower hash wins
    whatever the depth. One extra op (here an Add) decides A."""
    def build(n):
        g = mk("O", "O1", "Create", name="g")
        x = mk("O", "O1", "SetProfile", [g], nonce=n, name="x")
        ad = mk("O", "O2", "Add", [g], member="A")
        y = mk("O", "O2", "SetProfile", [ad], name="y")
        return [g, x, ad, y]
    ops = flip(build, lambda o: o[1].h < o[3].h)       # x has the lower hash
    out = show("tie", ops, [("A later", TEXT), ("B lower_hash", replace(TEXT, tie="lower_hash"))])
    assert out["A later"][0][0].profile["name"] == "y"
    assert out["B lower_hash"][0][0].profile["name"] == "x"


@case
def tie_needs_the_role():
    """Orch's check: nobody without the role gains by the tie. A member writes a
    SetProfile with predecessors deep in the log (to win under A) and one with
    a ground hash (to win under B). Both are rejected and change nothing; an
    op that is rejected never counts as a competitor (step 3 comes first)."""
    ops, last = chain(*add("C"))
    x = mk("O", "O1", "SetProfile", [last], name="x")
    c1 = mk("C", "C1", "SetProfile", [x], name="c")       # deeper than x
    ops += [x, c1]
    for cfg in (TEXT, replace(TEXT, tie="lower_hash"), PROPOSED):
        S = one(ops, cfg)
        assert S.profile["name"] == "x"
        assert one(ops[:-1], cfg).key() == S.key()
    show("tie", ops, [("A", TEXT), ("B", replace(TEXT, tie="lower_hash"))])


@case
def tie_by_op_or_field():
    """Orch's question 1. One admin sets send=admins_only, the other at the same
    moment add_members=all. As the text stands ("the one ... wins"), the later
    op wins as a whole and read-only is lost without anybody reopening. By
    field, both stand."""
    def build(n):
        ops, last = chain(*add("A", "C"), ("SetRole", dict(member="A", role="admin")))
        ro = mk("O", "O1", "SetPolicy", [last], send="admins_only", cutoffs=(("C", 3),))
        am = mk("A", "A1", "SetPolicy", [last], nonce=n, add_members="all")
        return ops + [ro, am]
    ops = flip(build, lambda o: before(o, o[-2], o[-1]))   # read-only sorts first
    out = show("fields", ops, [("by op (text)", TEXT),
                                ("by field", replace(TEXT, fields="fieldwise")),
                                ("whole record", replace(TEXT, fields="whole"))])
    assert out["by op (text)"][0][0].policy["send"] == "all"
    assert out["by field"][0][0].policy == {"send": "admins_only", "add_members": "all"}
    assert out["whole record"][0][0].policy["send"] == "all"


@case
def tie_looser_wins_policy():
    """Orch's question 2, read-only. The group is read-only; one admin reopens
    (send=all), the owner at the same moment closes again with fresh cut-offs.
    "Later" picks by (depth, hash), so either can win; when the reopening wins,
    C's message 8, which the owner had stopped (cut-off 6), is shown."""
    def build(n):
        ops, last = chain(*add("A", "C"), ("SetRole", dict(member="A", role="admin")))
        p0 = mk("O", "O1", "SetPolicy", [last], send="admins_only", cutoffs=(("C", 3),))
        reopen = mk("A", "A1", "SetPolicy", [p0], nonce=n, send="all", cutoffs=(("C", 4),))
        close = mk("O", "O2", "SetPolicy", [p0], send="admins_only", cutoffs=(("C", 6),))
        return ops + [p0, reopen, close]
    m = Msg("C", "C1", 0, 8)
    shown = {}
    for want in (True, False):
        ops = flip(build, lambda o, w=want: before(o, o[-1], o[-2]) == w)  # reopen later?
        print(f"-- reopening sorts {'later' if want else 'earlier'}")
        out = show("restrict", ops, [("A later", TEXT)])
        S = out["A later"][0][0]
        shown[want] = visible(m, S)
        print(f"  C's message 8 shown: {shown[want]}")
    assert shown == {True: True, False: False}


@case
def tie_looser_wins_mute():
    """Orch's question 2, mute. C is muted (cut-off 3). Admin A unmutes
    (resume 4); the owner at the same moment mutes again (cut-off 6). Whichever
    sorts later wins: C's message 8 is shown or not by the hash. The same with
    B (lower hash): only the coin is different."""
    def build(n):
        ops, last = chain(*add("A", "C"), ("SetRole", dict(member="A", role="admin")))
        m1 = mk("O", "O1", "Mute", [last], member="C", cutoff=3, until=None)
        un = mk("A", "A1", "Unmute", [m1], nonce=n, member="C", resume=4)
        m2 = mk("O", "O2", "Mute", [m1], member="C", cutoff=6, until=None)
        return ops + [m1, un, m2]
    m = Msg("C", "C1", 0, 8)
    shown = {}
    for want in (True, False):
        ops = flip(build, lambda o, w=want: before(o, o[-1], o[-2]) == w)
        print(f"-- Unmute sorts {'later' if want else 'earlier'}")
        out = show("mute", ops, [("A later", TEXT)])
        S = out["A later"][0][0]
        shown[want] = visible(m, S)
        print(f"  C's message 8 shown: {shown[want]}")
    assert shown == {True: True, False: False}


# --------------------------------------------------------------------------
# 2. Voiding: a system of equations

def _cycle(k):
    """k accounts are promoted at the same moment by k different admins (O1, O2,
    and pre-made admins), and each removes the next."""
    names = ["X", "Y", "Z"][:k]
    promoters = [("O", "O1"), ("O", "O2"), ("W", "W1")][:k]
    steps = add(*names, "W") + [("SetRole", dict(member="W", role="admin"))]
    ops, last = chain(*steps)
    proms, rems = [], []
    for (acc, dev), n in zip(promoters, names):
        p = mk(acc, dev, "SetRole", [last], member=n, role="admin")
        proms.append(p)
    for i, n in enumerate(names):
        rems.append(mk(n, n + "1", "Remove", [proms[i]], member=names[(i + 1) % k]))
    return ops + proms + rems


@case
def void_two_cycle():
    """X and Y are promoted at the same moment; X removes Y and Y removes X, each
    entitled in its own predecessors. Step 4 with "applied" has two solutions
    (X stays, or Y stays). HLD §10.4's claim that no pair of concurrent ops can
    leave roles in a cycle does not hold once promotions are concurrent."""
    ops = _cycle(2)
    out = show("cycle2", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])
    assert len(out["TEXT"]) == 2
    assert len(out["PROPOSED"]) == 1
    S = out["PROPOSED"][0][0]
    assert S.roles["X"] == S.roles["Y"] == "admin"


@case
def void_three_cycle():
    """Three promoted at the same moment, each removing the next: the literal
    rule has no solution at all."""
    ops = _cycle(3)
    out = show("cycle3", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])
    assert len(out["TEXT"]) == 0
    assert len(out["PROPOSED"]) == 1


@case
def void_voider_void():
    """The voiding op is void itself. O removes admin A; A (not seeing it) removes
    B; B, promoted by O2 at the same moment, removes C. As written ("applied"):
    A's Remove is void, so it voids nothing, and C is removed. If a voider counted
    whenever it was authorised, C would stay; see void_rogue_voider for why that
    reading is dangerous."""
    ops, last = chain(*add("A", "B", "C"), ("SetRole", dict(member="A", role="admin")))
    r0 = mk("O", "O1", "Remove", [last], member="A")
    r1 = mk("A", "A1", "Remove", [last], member="B")
    p = mk("O", "O2", "SetRole", [last], member="B", role="admin")
    r2 = mk("B", "B1", "Remove", [p], member="C")
    ops += [r0, r1, p, r2]
    out = show("voider", ops, [("applied (text)", TEXT),
                                ("authorised", replace(TEXT, voider="authorised")),
                                ("PROPOSED", PROPOSED)])
    assert "C" not in out["applied (text)"][0][0].roles
    assert "C" in out["authorised"][0][0].roles
    assert "C" not in out["PROPOSED"][0][0].roles


@case
def void_rogue_voider():
    """Why a voider must be applied: admin A is removed; with a changed app A
    writes Remove(B), B a member, with predecessors from before its removal.
    Under "authorised" that forged op voids every op B wrote since that point,
    for ever; as written ("applied") it is void and voids nothing."""
    ops, last = chain(*add("A", "B"), ("SetRole", dict(member="A", role="admin")),
                      ("SetPolicy", dict(add_members="all")))
    r0 = mk("O", "O1", "Remove", [last], member="A")
    rot = mk("O", "O1", "RotateSecret", [r0])
    b1 = mk("B", "B1", "Add", [rot], member="Z")
    forged = mk("A", "A1", "Remove", [last], member="B")
    ops += [r0, rot, b1, forged]
    out = show("rogue", ops, [("applied (text)", TEXT),
                               ("authorised", replace(TEXT, voider="authorised"))])
    assert "Z" in out["applied (text)"][0][0].roles
    assert "Z" not in out["authorised"][0][0].roles


@case
def void_owner_beats_admin():
    """A removes B while B removes C, with A the owner and B an admin: decided.
    O's Remove(B) voids B's concurrent Remove(C); C stays."""
    ops, last = chain(*add("B", "C"), ("SetRole", dict(member="B", role="admin")))
    ra = mk("O", "O1", "Remove", [last], member="B")
    rb = mk("B", "B1", "Remove", [last], member="C")
    ops += [ra, rb]
    for cfg in (TEXT, PROPOSED):
        S = one(ops, cfg)
        assert "B" not in S.roles and "C" in S.roles
    show("decided", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])


@case
def void_admin_removes_new_admin():
    """Admin A removes member X while the owner promotes X at the same moment.
    As written both apply: an admin has removed an admin, which §10.4 forbids.
    PROPOSED: an act against Y is void if a concurrent applied op raises Y to the
    actor's rank."""
    ops, last = chain(*add("A", "X"), ("SetRole", dict(member="A", role="admin")))
    rm = mk("A", "A1", "Remove", [last], member="X")
    pr = mk("O", "O2", "SetRole", [last], member="X", role="admin")
    ops += [rm, pr]
    out = show("raise", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])
    assert "X" not in out["TEXT"][0][0].roles
    assert out["PROPOSED"][0][0].roles["X"] == "admin"


# --------------------------------------------------------------------------
# 3. "The state produced by its own predecessors"

@case
def pred_rejected_backdoor():
    """An op whose predecessor was rejected. Admin X is removed. With a changed
    app X promotes accomplice Y, with predecessors from before its removal (void:
    concurrent with the removal). Y then adds Z with predecessors {X's op} only.
    Local reading: in Y's own predecessors X is admin, so Y is admin, and no op
    removes Y, so Y's Add stands. Y can do this for ever, always on the same old
    predecessor. Global reading: X's promotion is rejected in the log, so Y is a
    member and Y's Add is rejected."""
    ops, last = chain(*add("X", "Y"), ("SetRole", dict(member="X", role="admin")))
    r0 = mk("O", "O1", "Remove", [last], member="X")
    rot = mk("O", "O1", "RotateSecret", [r0])
    f = mk("X", "X1", "SetRole", [last], member="Y", role="admin")
    g = mk("Y", "Y1", "Add", [f], member="Z")
    later = mk("O", "O1", "SetProfile", [rot], name="much later")
    g2 = mk("Y", "Y1", "SetProfile", [f], name="still admin")
    ops += [r0, rot, f, g, later, g2]
    out = show("pred", ops, [("local (text)", TEXT),
                              ("global", replace(TEXT, pred_state="global")),
                              ("PROPOSED", PROPOSED)])
    assert "Z" in out["local (text)"][0][0].roles
    assert "Z" not in out["global"][0][0].roles
    assert "Z" not in out["PROPOSED"][0][0].roles


# --------------------------------------------------------------------------
# 4. Rule 5: when to recompute

@case
def rule5_append_does_not_void():
    """Rule 5 recomputes only when a new op sorts before the tip. Member X adds W
    (add_members=all); the owner, not seeing it, writes one op and then Remove(X).
    Remove(X) sorts after X's Add, so a member who has X's Add already appends
    the Remove and keeps W; a member who gets them in the other order (or replays
    the whole log) voids X's Add. Two members, two states."""
    import explore as E
    ops, last = chain(("SetPolicy", dict(add_members="all")), *add("X"))
    p = mk("X", "X1", "Add", [last], member="W")
    s = mk("O", "O2", "SetProfile", [last], name="n")
    r = mk("O", "O2", "Remove", [s], member="X")
    ops += [p, s, r]
    show("rule5", ops, [("full replay", PROPOSED)])
    full = one(ops, PROPOSED).key()
    inc1 = E.incremental(ops, PROPOSED)                 # X's Add arrives first
    inc2 = E.incremental(ops[:-3] + [s, r, p], PROPOSED)
    print(f"  incremental, X's Add first : W member = {'W' in dict(inc1[1])}")
    print(f"  incremental, Remove first  : W member = {'W' in dict(inc2[1])}")
    assert inc1 != full and inc2 == full


# --------------------------------------------------------------------------
# 5. Mute and the log

@case
def mute_voids_leave():
    """§13 step 4 voids every op of X concurrent with Mute(X); §10.4 says a muted
    member "may still send ... Leave". As written, C's Leave concurrent with its
    mute is void and C stays in the group."""
    ops, last = chain(*add("C"))
    m = mk("O", "O1", "Mute", [last], member="C", cutoff=0, until=None)
    lv = mk("C", "C1", "Leave", [last])
    ops += [m, lv]
    out = show("muteleave", ops, [("TEXT", TEXT),
                                   ("all_but_leave", replace(TEXT, mute_voids="all_but_leave")),
                                   ("PROPOSED (none)", PROPOSED)])
    assert "C" in out["TEXT"][0][0].roles
    assert "C" not in out["PROPOSED (none)"][0][0].roles


@case
def mute_admin_ops():
    """What may a muted admin do in the log? A concurrent SetProfile by a muted
    admin is void, the same op written after seeing the mute is applied: mute
    is stronger when concurrent than when sequential."""
    ops, last = chain(*add("A"), ("SetRole", dict(member="A", role="admin")))
    m = mk("O", "O1", "Mute", [last], member="A", cutoff=0, until=None)
    conc = mk("A", "A1", "SetProfile", [last], picture="concurrent")
    seq = mk("A", "A1", "SetProfile", [m, conc], name="after mute")
    ops += [m, conc, seq]
    out = show("muteadmin", ops, [("TEXT", TEXT), ("PROPOSED (none)", PROPOSED)])
    S = out["TEXT"][0][0]
    assert S.profile.get("picture") is None and S.profile["name"] == "after mute"
    assert out["PROPOSED (none)"][0][0].profile.get("picture") == "concurrent"


# --------------------------------------------------------------------------
# 6. TransferOwner

def _two_transfers(n):
    ops, last = chain(*add("Y", "Z"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="Y")
    t2 = mk("O", "O2", "TransferOwner", [last], nonce=n, to="Z")
    return ops + [t1, t2]


@case
def transfer_two_devices():
    """Two transfers from the owner's two devices at the same moment."""
    ops = _two_transfers(0)
    out = show("transfer", ops, [("sequential (text)", TEXT),
                                  ("first", replace(TEXT, transfer="first")),
                                  ("both_void (PROPOSED)", PROPOSED)])
    later = Log(ops).order[-1]
    assert out["sequential (text)"][0][0].owner == Log(ops).ops[later].arg("to")
    assert out["both_void (PROPOSED)"][0][0].owner == "O"


@case
def transfer_target_removed():
    """Owner transfers to Y while admin A removes member Y: as written both
    apply and the owner is not a member; nobody can act as owner again."""
    ops, last = chain(*add("A", "Y"), ("SetRole", dict(member="A", role="admin")))
    t = mk("O", "O1", "TransferOwner", [last], to="Y")
    rm = mk("A", "A1", "Remove", [last], member="Y")
    ops += [t, rm]
    out = show("transfer", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])
    S = out["TEXT"][0][0]
    assert S.owner == "Y" and "Y" not in S.roles
    assert out["PROPOSED"][0][0].roles["Y"] == "owner"


@case
def transfer_target_leaves():
    """Owner transfers to Y while Y leaves: as written the owner is gone. The
    first fix tried (the transfer is void if its target leaves) closes a cycle
    with Remove(Y) that has no solution (transfer_cycle_first_fix). PROPOSED:
    the Leave is void; Y, now owner, leaves only after transferring."""
    ops, last = chain(*add("Y"))
    t = mk("O", "O1", "TransferOwner", [last], to="Y")
    lv = mk("Y", "Y1", "Leave", [last])
    ops += [t, lv]
    out = show("transfer", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])
    S = out["TEXT"][0][0]
    assert S.owner == "Y" and "Y" not in S.roles
    assert out["PROPOSED"][0][0].roles["Y"] == "owner"


@case
def transfer_cycle_first_fix():
    """Found by explore.py in my own first proposal: with "a transfer is void if
    its target leaves concurrently", Remove(D) voids D's Leave, D's Leave voids
    the transfer to D, the transfer voids Remove(D) (raise guard): no solution."""
    ops, last = chain(*add("D"))
    t = mk("O", "O2", "TransferOwner", [last], to="D")
    rm = mk("O", "O1", "Remove", [last], member="D")
    lv = mk("D", "D1", "Leave", [last])
    ops += [t, rm, lv]
    first = replace(PROPOSED, leave_void_by_transfer=False, transfer_needs_target=True)
    out = show("cycle", ops, [("first fix", first), ("PROPOSED", PROPOSED)])
    assert len(out["first fix"]) == 0 and len(out["PROPOSED"]) == 1


@case
def transfer_and_promote():
    """Owner transfers to Y from one device and promotes Y to admin from the
    other: if the promotion sorts later it overwrites ownership, and the state
    has an owner whose role is admin."""
    def build(n):
        ops, last = chain(*add("Y"))
        t = mk("O", "O1", "TransferOwner", [last], to="Y")
        p = mk("O", "O2", "SetRole", [last], nonce=n, member="Y", role="admin")
        return ops + [t, p]
    ops = flip(build, lambda o: before(o, o[-2], o[-1]))
    out = show("promote", ops, [("TEXT", TEXT), ("PROPOSED", PROPOSED)])
    assert out["TEXT"][0][0].flags
    assert out["PROPOSED"][0][0].roles["Y"] == "owner"


# --------------------------------------------------------------------------
# 7. RotateSecret

@case
def rotate_concurrent_leak():
    """The owner removes X and rotates. Member B, not seeing the removal, rotates
    too (any member may: the table has no row) and gives the new secret to the
    members it knows, X among them. If B's rotation sorts later it is the secret
    in force, and X reads what is written after its removal."""
    ops, last = chain(*add("X", "B"))
    rm = mk("O", "O1", "Remove", [last], member="X")
    r1 = mk("O", "O1", "RotateSecret", [rm])
    b1 = mk("B", "B1", "RotateSecret", [last])
    b2 = mk("B", "B1", "RotateSecret", [b1], nonce=1)
    b3 = mk("B", "B1", "RotateSecret", [b2], nonce=2)   # deeper than r1
    ops += [rm, r1, b1, b2, b3]
    for name, cfg in (("TEXT", TEXT), ("PROPOSED", PROPOSED)):
        log, r, states = run(ops, cfg)
        S, st = states[0]
        hold = M.secret_holders(log, cfg, st, S)
        print(f"  {name:9} secret from {log.label(S.secret)}; removed X holds it: {'X' in hold}")
        if name == "TEXT":
            assert "X" in hold
        else:
            assert "X" not in hold
    print(Log(ops).show())


@case
def rotate_misses_newcomer():
    """Owner adds N while member B rotates at the same moment. B gives its new
    secret to the members it knows; N's welcome carries the old one. Under every
    reading N cannot read the secret in force until someone sends it."""
    ops, last = chain(*add("B"))
    an = mk("O", "O1", "Add", [last], member="N")
    rb = mk("B", "B1", "RotateSecret", [last])
    ops += [an, rb]
    for name, cfg in (("TEXT", TEXT), ("PROPOSED", PROPOSED)):
        log, r, states = run(ops, cfg)
        S, st = states[0]
        hold = M.secret_holders(log, cfg, st, S)
        print(f"  {name:9} N holds the secret in force: {'N' in hold}")
        assert "N" not in hold


# --------------------------------------------------------------------------
# 8. Cut-offs and messages

@case
def cutoff_new_chain():
    """§10.4's cut-off is "the muted member's last sender-chain counter". A
    member's device starts a new chain every 7 days or 1000 messages (§10.2),
    counting from 0 again; a changed app starts one at once. By counter alone,
    message 1 of the new chain is below the cut-off and shown."""
    ops, last = chain(*add("C"))
    m = mk("O", "O1", "Mute", [last], member="C", until=None, cutoff=5)
    S = one(ops + [m], TEXT)
    m_new = Msg("C", "C1", chain=1, counter=1)
    S2 = one(ops + [mk("O", "O1", "Mute", [last], member="C", until=None,
                       cutoff=(("C1", (0, 5)),))], TEXT)
    a = visible(m_new, S, cut="counter")
    b = visible(m_new, S2, cut="chain")
    print(f"  cut-off by counter: new chain's message 1 shown = {a}")
    print(f"  cut-off by (device, chain, counter): shown = {b}")
    assert a and not b


@case
def cutoff_new_device():
    """A device linked after the mute has no counter in the cut-off. By counter
    alone its message 0 is shown; naming devices, a device not named is above."""
    ops, last = chain(*add("C"))
    S = one(ops + [mk("O", "O1", "Mute", [last], member="C", until=None, cutoff=5)], TEXT)
    S2 = one(ops + [mk("O", "O1", "Mute", [last], member="C", until=None,
                       cutoff=(("C1", (0, 5)),))], TEXT)
    msg = Msg("C", "C2", chain=0, counter=0)
    a, b = visible(msg, S, cut="counter"), visible(msg, S2, cut="chain")
    print(f"  new device C2, by counter: shown = {a}; by device: shown = {b}")
    assert a and not b


@case
def cutoff_until():
    """Mute{until}: judged by the sender's time, a changed app dates a message
    after `until` and it is shown at once; judged by each receiver's clock,
    members who look at different times disagree."""
    ops, last = chain(*add("C"))
    S = one(ops + [mk("O", "O1", "Mute", [last], member="C", until=1000, cutoff=5)], TEXT)
    msg = Msg("C", "C1", 0, 9, sent_ms=2000)          # really sent at 500, dated 2000
    print(f"  by sender time: shown = {visible(msg, S, clock='sender')}")
    print(f"  receiver at 900: {visible(msg, S, clock='receiver', now_ms=900)}, "
          f"receiver at 1100: {visible(msg, S, clock='receiver', now_ms=1100)}")
    assert visible(msg, S, clock="sender")
    assert visible(msg, S, clock="receiver", now_ms=900) != \
        visible(msg, S, clock="receiver", now_ms=1100)


@case
def cutoff_after_unmute():
    """Mute (cut-off 5), then Unmute (resume 10). Message 7 was sent while muted.
    A program that checks only whether C is muted *now* shows it after the
    Unmute; one that keeps the gap (5, 10) hides it. Which one a member runs
    decides whether a late-arriving message 7 is shown."""
    ops, last = chain(*add("C"))
    m = mk("O", "O1", "Mute", [last], member="C", until=None, cutoff=5)
    u = mk("O", "O1", "Unmute", [m], member="C", resume=10)
    S = one(ops + [m, u], TEXT)
    msg = Msg("C", "C1", 0, 7)
    now_only = "C" not in S.muted
    print(f"  checks the mute now: shown = {now_only}; keeps the gap: shown = {visible(msg, S)}")
    assert now_only and not visible(msg, S)


@case
def cutoff_missing_member():
    """Read-only with cut-offs for every non-admin it knows; N is added at the
    same moment, or admin A demoted later. Nobody wrote a cut-off for them."""
    ops, last = chain(*add("A", "C"), ("SetRole", dict(member="A", role="admin")))
    ro = mk("O", "O1", "SetPolicy", [last], send="admins_only", cutoffs=(("C", 3),))
    an = mk("A", "A1", "Add", [last], member="N")
    S = one(ops + [ro, an], PROPOSED)
    msg = Msg("N", "N1", 0, 0)
    a, b = visible(msg, S, missing="free"), visible(msg, S, missing="closed")
    print(f"  N's message 0 in a read-only group: no cut-off = no limit: {a}; "
          f"no cut-off = closed: {b}")
    assert a and not b


# --------------------------------------------------------------------------
# 9. A removed member with a changed app

@case
def removed_old_preds_and_equivocation():
    """Removed admin X writes Remove(B) and SetProfile with predecessors from
    before its removal, and sends one to some members and the other to the
    rest. Each is concurrent with X's removal and void wherever it lands; once
    the sets are joined, all members agree. What the text does not give is
    the rule that makes the sets join (who passes ops on)."""
    ops, last = chain(*add("X", "B"), ("SetRole", dict(member="X", role="admin")))
    r0 = mk("O", "O1", "Remove", [last], member="X")
    rot = mk("O", "O1", "RotateSecret", [r0])
    e1 = mk("X", "X1", "Remove", [last], member="B")
    e2 = mk("X", "X1", "SetProfile", [last], name="mine")
    base = ops + [r0, rot]
    for cfg in (TEXT, PROPOSED):
        s1 = one(base + [e1], cfg)
        s2 = one(base + [e2], cfg)
        s3 = one(base + [e1, e2], cfg)
        s0 = one(base, cfg)
        assert s1.key() == s2.key() == s3.key() == s0.key()
    show("rogue", base + [e1, e2], [("TEXT", TEXT), ("PROPOSED", PROPOSED)])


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
