"""Cases for keys.py: M5b-layouts §4.3 (third draft, 92972563) with spec §6.3 rules 1, 5(f), 6(c).

    python keys_cases.py [name ...]

A device X1's true key is "k:X1"; a cheat M signs with "k:M1" whatever it claims to be.
"""
from __future__ import annotations

import sys
from dataclasses import replace

import keys as K
from draft2 import TEXT
from draft2_cases import describe
from model import mk

CASES = {}


def case(f):
    CASES[f.__name__] = f
    return f


def T(d):
    return f"k:{d}"


def lst(*devs, fake=None):
    """A list of keys: the true ones of `devs`, or `fake` for each."""
    return tuple(sorted((d, fake or T(d)) for d in devs))


def op(author, device, kind, preds=(), key=None, nonce=0, **args):
    return mk(author, device, kind, preds, nonce=nonce, key=key or T(device), **args)


KC = K.KTEXT          # the readings the cases run under: K.KTEXT (the words) or K.V9 (orch's six)


def run(ops, arrival=None, sessions=None, kcfg=None, cfg=TEXT, quiet=False):
    """The arrival order is the order in which the case lists the operations."""
    if kcfg is None:
        kcfg = KC
    if arrival is None:
        arrival = [o.h for o in ops]
    states, g = K.outcome(ops, cfg, arrival, sessions=sessions, kcfg=kcfg)
    if not quiet:
        if not states:
            print("    no solution")
        for i, (S, st) in enumerate(states):
            why = g.why_void(st)
            void = ", ".join(f"{g.log.ops[h].short_k()} ({w})" for h, w in why.items()) or "-"
            print(f"    #{i + 1} {describe(S)} reigns={g.owners}\n       void: {void}")
    return states, g


def one(ops, **kw):
    states, g = run(ops, **kw)
    assert len(states) == 1, f"{len(states)} states"
    return states[0][0], states[0][1], g


def base(members=("A", "B", "M", "X", "D"), admins=("A",), members_add=False):
    """O founds the group; both of O's devices are listed; each member is added with a join key
    and writes its first Devices, signed with it, listing both devices; A is promoted with the
    keys O has heard in sessions."""
    c = op("O", "O1", "Create", name="g")
    ops = [c]
    last = op("O", "O1", "Devices", [c], keys=lst("O1", "O2"), revoke=None, join=None)
    ops.append(last)
    if members_add:
        last = op("O", "O1", "SetPolicy", [last], add_members="all")
        ops.append(last)
    for x in members:
        a = op("O", "O1", "Add", [last], member=x, join=f"j:{x}")
        d = op(x, f"{x}1", "Devices", [a], keys=lst(f"{x}1", f"{x}2"), revoke=None, join=f"j:{x}")
        ops += [a, d]
        last = d
    for x in admins:
        last = op("O", "O1", "SetRole", [last], member=x, role="admin", keys=lst(f"{x}1", f"{x}2"))
        ops.append(last)
    return ops, last


def short_k(self):
    a = ",".join(f"{k}={v.hex()[:6] if isinstance(v, bytes) else v}" for k, v in self.args
                 if k not in ("cutoff", "keys", "transfer"))
    return f"{self.device} {self.kind}({a})"


from model import Op  # noqa: E402
Op.short_k = short_k


# --------------------------------------------------------------------------------------------
@case
def k_honest():
    """Honest: everybody's keys as listed. The same state as without keys, and S's keys the true
    ones."""
    ops, last = base()
    r = op("A", "A2", "Remove", [last], member="B")
    t = op("O", "O2", "TransferOwner", [r], to="D", keys=lst("D1", "D2"))
    a = op("D", "D2", "Accept", [t], transfer=t.h)
    m = op("D", "D1", "Mute", [a], member="X")
    S, st, g = one(ops + [r, t, a, m])
    assert S.owner == "D" and "B" not in S.roles and "X" in S.muted
    assert g.keys_now("D") == lst("D1", "D2") and g.keys_now("A") == lst("A1", "A2")


@case
def k_copy_old_hash():
    """Orch's copy (after 92972563): O removes M. M takes that Remove, puts its own key in and
    signs it, and sends the copy first. With the old hash the copy has the Remove's op_hash: it
    has no effect, and the real one is "known already". M stays in."""
    ops, last = base()
    r = op("O", "O1", "Remove", [last], member="M")
    copy = op("O", "O1", "Remove", [last], key=T("M1"), member="M")
    old = replace(KC, op_hash="old")
    got, arr = K.received(ops + [copy, r], old)
    S, st, g = one(got, arrival=arr, kcfg=old)
    assert "M" in S.roles, "the copy should have won"
    got, arr = K.received(ops + [copy, r], KC)
    S2, st2, g2 = one(got, arrival=arr)
    assert "M" not in S2.roles and st2[r.h] and not st2[copy.h]


@case
def k_copy_create():
    """The same with Create (orch): with the old hash, group_id doesn't hold the founder's key. A
    copy of Create with M's key, given first to a newcomer, makes M the founder there."""
    ops, last = base()
    c = ops[0]
    fake = op("O", "O1", "Create", key=T("M1"), name="g")
    old = replace(KC, op_hash="old")
    # M signs as O1 with its own key; the newcomer gets the copy of Create first, then the log
    tail2 = op("O", "O1", "Remove", [last], key=T("M1"), member="A")
    got, arr = K.received([fake] + ops + [tail2], old)
    S, st, g = one(got, arrival=arr, kcfg=old)
    assert "A" not in S.roles, "with the old hash M acts as the founder"
    print("    and O's own operations have no effect there:", [g.log.ops[h].short_k() for h in g.log.order
                                                             if g._no_effect(h)][:4])
    got, arr = K.received(ops + [tail2], KC)
    S2, st2, _ = one(got, arrival=arr)
    assert "A" in S2.roles and not st2[tail2.h]


@case
def k_old_owner_dated_back():
    """Orch's: O gave the group to D. Later O offers it to "D" once more, dated back to the first
    reign, lists O's own keys, and accepts as D with O's key. Under the third draft that Accept
    isn't a start (its key isn't D's), so O can't act as today's owner."""
    ops, last = base()
    t = op("O", "O1", "TransferOwner", [last], to="D", keys=lst("D1", "D2"))
    a = op("D", "D1", "Accept", [t], transfer=t.h)
    rm = op("D", "D1", "Remove", [a], member="O")
    t2 = op("O", "O2", "TransferOwner", [last], to="D", keys=lst("D1", fake=T("O2")))
    a2 = op("D", "D1", "Accept", [t2], key=T("O2"), transfer=t2.h)
    act = op("D", "D1", "Remove", [a2, rm], key=T("O2"), member="A")
    S, st, g = one(ops + [t, a, rm, t2, a2, act])
    assert S.owner == "D" and "A" in S.roles and "O" not in S.roles and not st[act.h]
    print("  where the forged Accept came first (a device that was off throughout), no session:")
    S2, st2, _ = one(ops + [t2, a2, t, a, rm, act])
    assert "A" not in S2.roles and st2[act.h], "O acts as D there"
    print("  the same, with a session to D's devices:")
    sess = {("D", "D1"): T("D1"), ("D", "D2"): T("D2")}
    S3, st3, _ = one(ops + [t2, a2, t, a, rm, act], sessions=sess)
    assert "A" in S3.roles and not st3[act.h]
    print("  the same, but O's list names a device D9 that D doesn't have; session to D1, D2:")
    t4 = op("O", "O2", "TransferOwner", [last], nonce=4, to="D", keys=(("D9", T("O2")),))
    a4 = op("D", "D9", "Accept", [t4], key=T("O2"), transfer=t4.h)
    act4 = op("D", "D9", "Remove", [a4, rm], key=T("O2"), member="A")
    S4, st4, _ = one(ops + [t4, a4, t, a, rm, act4], sessions=sess)
    if KC.manifest:
        assert "A" in S4.roles and not st4[act4.h]
    else:
        assert "A" not in S4.roles and st4[act4.h], "found: only the manifest could stop it"


@case
def k_adder_revokes_admin():
    """M was A's adder and knows A's join seed. A is an admin now, listed by O. M writes "A"'s
    Devices revoking A2, signed with A's join key and M's key, dated back. Judged by A's keys
    (the promotion's), it counts for nothing: A2's Remove of B stands."""
    ops, last = base(members=("M",), admins=())
    a = op("M", "M1", "Add", [last], member="A", join="j:A")       # members may not add: O adds
    a = op("O", "O1", "Add", [last], member="A", join="j:A")
    dA = op("A", "A1", "Devices", [a], keys=lst("A1", "A2"), revoke=None, join="j:A")
    p = op("O", "O1", "SetRole", [dA], member="A", role="admin", keys=lst("A1", "A2"))
    fake = op("A", "A1", "Devices", [a], key=T("M1"), keys=lst("A1", fake=T("M1")), revoke="A2", join="j:A")
    b = op("O", "O1", "Add", [p], member="B", join="j:B")
    r = op("A", "A2", "Remove", [b], member="B")
    S, st, g = one(ops + [a, dA, p, b, r, fake])
    assert "B" not in S.roles and st[r.h]


@case
def k_lying_adder_member():
    """What §4.3 leaves: M adds X (members may add) and writes X's first Devices with its own
    keys before X does. M speaks for X as a plain member, until a session with X shows it. With a
    session, nothing of M's Devices counts, and (reading "replace") nothing of X's either."""
    ops, last = base(members=("M", "B"), admins=(), members_add=True)
    a = op("M", "M1", "Add", [last], member="X", join="j:X")
    fake = op("X", "X1", "Devices", [a], key=T("M1"), keys=lst("X1", fake=T("M1")), revoke=None, join="j:X")
    real = op("X", "X1", "Devices", [a], keys=lst("X1", "X2"), revoke=None, join="j:X")
    rx = op("X", "X1", "Add", [fake, real], key=T("M1"), member="Y", join="j:Y")
    print("  no session:")
    S, st, g = one(ops + [a, fake, real, rx])
    assert "Y" in S.roles
    sess = {("X", "X1"): T("X1"), ("X", "X2"): T("X2")}
    print("  with a session to X:")
    S2, st2, g2 = one(ops + [a, fake, real, rx], sessions=sess)
    assert "Y" not in S2.roles
    print("    X's keys now:", g2.keys_now("X"))
    print("  reading session=add:")
    S3, st3, g3 = one(ops + [a, fake, real, rx], sessions=sess, kcfg=replace(KC, session="add"))
    print("    X's keys now:", g3.keys_now("X"))


@case
def k_admin_false_list():
    """An admin A promotes member X with A's own keys and acts as "X". O promotes X once more with
    X's true keys: what "X" did beside that is void (5(f)), and after it only X's keys count."""
    ops, last = base()
    p = op("A", "A1", "SetRole", [last], member="X", role="admin", keys=lst("X1", fake=T("A1")))
    fx = op("X", "X1", "Remove", [p], key=T("A1"), member="B")
    p2 = op("O", "O1", "SetRole", [p], member="X", role="admin", keys=lst("X1", "X2"))
    fx2 = op("X", "X1", "Mute", [p2, fx], key=T("A1"), member="M")
    rx = op("X", "X2", "Mute", [p2], member="D")
    S, st, g = one(ops + [p, fx, p2, fx2, rx])
    assert "B" in S.roles and "M" not in S.muted and "D" in S.muted
    assert not st[fx.h] and not st[fx2.h] and st[rx.h]


@case
def k_demoted_keeps_false_list():
    """An admin A promotes member X with false keys; the owner demotes X. "Whether X was demoted
    since isn't asked": X's true key still doesn't count, so X, a member, has no voice: X's own
    Add (members may add) and Leave are in the log and do nothing, A's "X" still writes. It ends
    only when somebody promotes X again."""
    ops, last = base(members_add=True)
    p = op("A", "A1", "SetRole", [last], member="X", role="admin", keys=lst("X1", fake=T("A1")))
    dm = op("O", "O1", "SetRole", [p], member="X", role="member")
    xa = op("X", "X1", "Add", [dm], member="Y", join="j:Y")
    fa = op("X", "X1", "Add", [dm], key=T("A1"), member="Z", join="j:Z")
    S, st, g = one(ops + [p, dm, xa, fa])
    print("    X's keys now:", g.keys_now("X"))
    assert "Y" not in S.roles and "Z" in S.roles, "found: the false list outlives the demotion"
    if KC.demote_keys:
        print("  the owner's demotion lists X's keys (sentence 3):")
        dm2 = op("O", "O1", "SetRole", [p], nonce=2, member="X", role="member", keys=lst("X1", "X2"))
        xa2 = op("X", "X1", "Add", [dm2], member="Y", join="j:Y")
        fa2 = op("X", "X1", "Add", [dm2], key=T("A1"), member="Z", join="j:Z")
        S2, st2, g2 = one(ops + [p, dm2, xa2, fa2])
        print("    X's keys now:", g2.keys_now("X"))
        assert "Y" in S2.roles and "Z" not in S2.roles


@case
def k_offer_one_device():
    """Honest: O has a session with D1 only, so the offer lists D1. D2's acts as the owner count
    by D's first Devices (signed with D's join key, listing both), which the offer's list leads
    to: D1 wrote it."""
    ops, last = base()
    t = op("O", "O1", "TransferOwner", [last], to="D", keys=lst("D1"))
    a = op("D", "D1", "Accept", [t], transfer=t.h)
    r = op("D", "D2", "Remove", [a], member="B")
    S, st, g = one(ops + [t, a, r])
    assert S.owner == "D" and "B" not in S.roles and st[r.h]


@case
def k_false_list_survives_readd():
    """An admin A promotes member X with A's keys; "X" (A) leaves. O adds X again with a new join
    key and X writes its first Devices with it. Row 3 ("was promoted") comes before row 4 and
    asks nothing about the Leave since, so A's list still counts for X: X's own Add (members may
    add) does nothing, A's "X" still writes."""
    ops, last = base(members_add=True)
    p = op("A", "A1", "SetRole", [last], member="X", role="admin", keys=lst("X1", fake=T("A1")))
    lv = op("X", "X1", "Leave", [p], key=T("A1"))
    ra = op("O", "O1", "Add", [lv], member="X", join="j:X:2")
    dv = op("X", "X1", "Devices", [ra], keys=lst("X1", "X2"), revoke=None, join="j:X:2")
    xa = op("X", "X1", "Add", [dv], member="Y", join="j:Y")
    fa = op("X", "X1", "Add", [dv], key=T("A1"), member="Z", join="j:Z")
    S, st, g = one(ops + [p, lv, ra, dv, xa, fa])
    print("    X's keys now:", g.keys_now("X"))
    if KC.reset == "orch":
        assert "X" in S.roles and "Y" in S.roles and "Z" not in S.roles
    else:
        assert "X" in S.roles and "Y" not in S.roles and "Z" in S.roles, "found"


@case
def k_former_admin_new_phone():
    """Honest: X was an admin (X1, X2 listed), was removed, and later O adds X again. X has a new
    phone X3 only (restored from the 24 words), whose first Devices is signed with the new join
    key. Row 3 still gives the old promotion's list, so X3 has no voice; a session tells X3's key,
    but under "replace" a session only replaces listed devices."""
    ops, last = base()
    p = op("O", "O1", "SetRole", [last], member="X", role="admin", keys=lst("X1", "X2"))
    rm = op("O", "O1", "Remove", [p], member="X")
    ra = op("O", "O1", "Add", [rm], member="X", join="j:X:2")
    dv = op("X", "X3", "Devices", [ra], keys=lst("X3"), revoke=None, join="j:X:2")
    lv = op("X", "X3", "Leave", [dv])
    sess = {("X", "X3"): T("X3")}
    S, st, g = one(ops + [p, rm, ra, dv, lv], sessions=sess)
    print("    X's keys now:", g.keys_now("X"))
    if KC.reset == "orch" or KC.session == "add":
        assert "X" not in S.roles
    else:
        assert "X" in S.roles, "found: X3's Leave does nothing"
    S2, _, g2 = one(ops + [p, rm, ra, dv, lv], sessions=sess, kcfg=replace(KC, session="add"))
    print("    with session=add, X's keys now:", g2.keys_now("X"))
    assert "X" not in S2.roles


@case
def k_leave_beside_promotion():
    """6(c): M added X and got X's first Devices in first, with M's key. "X" (M) leaves. Beside it
    O promotes X with X's true keys: the Leave's key isn't among the promotion's, so it's dropped
    and X stays. X's own Leave with X's key beside such a promotion is kept."""
    ops, last = base(members=("M", "B"), admins=(), members_add=True)
    a = op("M", "M1", "Add", [last], member="X", join="j:X")
    fake = op("X", "X1", "Devices", [a], key=T("M1"), keys=lst("X1", fake=T("M1")), revoke=None, join="j:X")
    real = op("X", "X1", "Devices", [fake], keys=lst("X1", "X2"), revoke=None, join="j:X")
    lv = op("X", "X1", "Leave", [real], key=T("M1"))
    p = op("O", "O1", "SetRole", [real], member="X", role="admin", keys=lst("X1", "X2"))
    S, st, g = one(ops + [a, fake, real, lv, p])
    assert S.roles.get("X") == "admin"
    lv2 = op("X", "X2", "Leave", [real], nonce=2)
    S2, _, _ = one(ops + [a, fake, real, lv, p, lv2], quiet=True)
    print("    X's own Leave beside as well, no session (M's Devices came first, X2 has no voice):",
          describe(S2))
    assert S2.roles.get("X") == "admin"
    sess = {("X", "X1"): T("X1"), ("X", "X2"): T("X2")}
    S3, _, _ = one(ops + [a, fake, real, lv, p, lv2], sessions=sess,
                   kcfg=replace(KC, session="add"), quiet=True)
    print("    the same with sessions (session=add):", describe(S3))
    assert "X" not in S3.roles


@case
def k_start_beside():
    """5(f), second half: an admin A promoted X with A's keys and as "X" removes B. Beside that, O
    offers the group to X with X's true keys and X accepts: the start of X's reign is beside
    "X"'s Remove, whose key isn't in the reign's list, so it's void."""
    ops, last = base()
    p = op("A", "A1", "SetRole", [last], member="X", role="admin", keys=lst("X1", fake=T("A1")))
    fx = op("X", "X1", "Remove", [p], key=T("A1"), member="B")
    t = op("O", "O1", "TransferOwner", [p], to="X", keys=lst("X1", "X2"))
    a = op("X", "X2", "Accept", [t], transfer=t.h)
    S, st, g = one(ops + [p, fx, t, a])
    assert S.owner == "X" and "B" in S.roles and not st[fx.h]


@case
def k_member_readds_admin():
    """Orch's test of sentence 2's wording: members may add; M, a plain member, adds admin A once
    more with a join key of M's, writes "A"'s first Devices with it and M's key, and as "A" removes
    member B. Under "promotions only if they have seen X's last Add" that works; under orch's
    sentence (only past a remaining Remove or Leave) A's promotion still counts and it doesn't."""
    ops, last = base(members_add=True)
    ra = op("M", "M1", "Add", [last], member="A", join="j:A:M")
    fd = op("A", "A1", "Devices", [ra], key=T("M1"), keys=lst("A1", fake=T("M1")), revoke=None, join="j:A:M")
    rb = op("A", "A1", "Remove", [fd], key=T("M1"), member="B")
    res = {}
    for reset in ("after_add", "orch"):
        S, st, g = one(ops + [ra, fd, rb], kcfg=replace(KC, reset=reset), quiet=True)
        res[reset] = S
        print(f"    reset={reset}: {describe(S)}; A's keys now {g.keys_now('A')}")
    assert "B" not in res["after_add"].roles, "the attack should work against that wording"
    assert "B" in res["orch"].roles


@case
def k_admin_readds_member():
    """Sentence 2 (orch, after 153e92f3): admin A removes plain member X, adds X again with a join
    key of A's, and writes X's first Devices for it with A's key before X does. Then "X" (A) adds
    Z, and X's own Add of Y comes. Under the third draft's words X's first join Devices of all
    stays first, so nothing changes; under sentence 2 A is X's adder now and, at apps without a
    session to X, speaks for X and silences X. A session to X ends it (sentences 1 and 4)."""
    ops, last = base(members_add=True)
    rm = op("A", "A1", "Remove", [last], member="X")
    ra = op("A", "A1", "Add", [rm], member="X", join="j:X:A")
    fd = op("X", "X1", "Devices", [ra], key=T("A1"), keys=lst("X1", fake=T("A1")), revoke=None, join="j:X:A")
    rd = op("X", "X1", "Devices", [fd], keys=lst("X1", "X2"), revoke=None, join="j:X:A")
    fz = op("X", "X1", "Add", [rd], key=T("A1"), member="Z", join="j:Z")
    xy = op("X", "X2", "Add", [rd], member="Y", join="j:Y")
    hist = ops + [rm, ra, fd, rd, fz, xy]
    S, st, g = one(hist, quiet=True)
    print(f"    no session: {describe(S)}; X's keys {g.keys_now('X')}")
    sess = {("X", "X1"): T("X1"), ("X", "X2"): T("X2")}
    S2, st2, g2 = one(hist, sessions=sess, quiet=True)
    print(f"    session to X: {describe(S2)}; X's keys {g2.keys_now('X')}")
    if KC.reset == "orch":
        assert "Z" in S.roles and "Y" not in S.roles, "found: A speaks for X and silences X"
        assert "Z" not in S2.roles and "Y" in S2.roles
    else:
        assert "Z" not in S.roles and "Y" in S.roles


@case
def k_reset_dated_back_remove():
    """Sentence 2 against a dated-back Remove: X was promoted by O. Admin B writes a Remove of X
    dated back to when X was a member, and adds X again with a join key of B's and a forged first
    Devices. The Remove is beside the promotion, so 6(c) drops it: no remaining Remove, nothing
    is reset, and B's "X" has no effect. The same with a promotion by admin A (level 2)."""
    for by in ("O", "A"):
        ops, last = base(members_add=True)
        p = op(by, f"{by}1", "SetRole", [last], member="X", role="admin", keys=lst("X1", "X2"))
        rm = op("B", "B1", "Remove", [last], member="X")          # dated back: hasn't seen p
        pb = op("O", "O1", "SetRole", [p], member="B", role="admin", keys=lst("B1", "B2"))
        ra = op("B", "B1", "Add", [rm, pb], member="X", join="j:X:B")
        fd = op("X", "X1", "Devices", [ra], key=T("B1"), keys=lst("X1", fake=T("B1")), revoke=None, join="j:X:B")
        fz = op("X", "X1", "Remove", [fd], key=T("B1"), member="D")
        S, st, g = one(ops + [p, rm, pb, ra, fd, fz], quiet=True)
        print(f"    promoted by {by}: {describe(S)}; X's keys {g.keys_now('X')}")
        assert S.roles.get("X") == "admin" and "D" in S.roles


@case
def k_thief_before_link():
    """Ninth draft, hole 1 (orch): X is promoted with X1's key only. X1 links X3, X1 is stolen,
    X3 revokes it. The thief removes M with X1's true key, dated back to before X3 was linked.
    Judged by what the Remove has seen, X3's key counts for nothing, nor does the revocation
    (V9: M is out). Judged by the Remove's list but followed by what the revocation has seen
    itself, X3's key counts, and the Remove is void (V10: M stays). No session with X3."""
    ops, last = base(admins=())
    p = op("O", "O1", "SetRole", [last], member="X", role="admin", keys=lst("X1"))
    ln = op("X", "X1", "Devices", [p], keys=lst("X3"), revoke=None, join=None)
    rv = op("X", "X3", "Devices", [ln], keys=(), revoke="X1", join=None)
    th = op("X", "X1", "Remove", [p], nonce=7, member="M")         # dated back, true key
    res = {}
    for name, kc in (("V9", K.V9), ("V10", K.V10)):
        S, st, g = one(ops + [p, ln, rv, th], kcfg=kc, quiet=True)
        res[name] = S
        print(f"    {name}: {describe(S)}")
    assert "M" not in res["V9"].roles, "the hole should be open under V9"
    assert "M" in res["V10"].roles


@case
def k_thief_before_first_devices():
    """Ninth draft, hole 2 (orch): X is added, X1 writes X's first Devices (X1, X2) with the join
    key; later X2 revokes X1, which was stolen. The thief adds Y (members may add) with X1's true
    key, dated back to between the Add and that Devices. The app has a session with the stolen
    phone only. With the operation having to have seen the Devices there is no list, the session
    tells X1's key, and X2's key follows from nothing (V9: Y is in). If it needn't have seen it,
    the list is that Devices', X2's revocation counts and the Add is void (V10: Y stays out)."""
    ops, last = base(members=("M", "B"), admins=(), members_add=True)
    a = op("O", "O1", "Add", [last], member="X", join="j:X")
    d = op("X", "X1", "Devices", [a], keys=lst("X1", "X2"), revoke=None, join="j:X")
    rv = op("X", "X2", "Devices", [d], keys=(), revoke="X1", join=None)
    th = op("X", "X1", "Add", [a], nonce=7, member="Y", join="j:Y")  # dated back, true key
    sess = {("X", "X1"): T("X1")}
    res = {}
    for name, kc in (("V9", K.V9), ("V10", K.V10)):
        S, st, g = one(ops + [a, d, rv, th], kcfg=kc, sessions=sess, quiet=True)
        res[name] = S
        print(f"    {name}: {describe(S)}")
    assert "Y" in res["V9"].roles, "the hole should be open under V9"
    assert "Y" not in res["V10"].roles


def _circle():
    ops, last = base(members=("M", "N"), admins=(), members_add=True)
    half = []
    for adder, x, victim in (("M", "B", "N"), ("N", "C", "M")):
        a = op(adder, f"{adder}1", "Add", [last], member=x, join=f"j:{x}:{adder}")
        d = op(x, f"{x}1", "Devices", [a], keys=lst(f"{x}1", f"{x}2"), revoke=None, join=f"j:{x}:{adder}")
        lv = op(x, f"{x}1", "Leave", [d])
        p = op("O", "O1", "SetRole", [d], member=x, role="admin", keys=lst(f"{x}1", f"{x}2"))
        r = op(x, f"{x}1", "Remove", [lv, p], member=victim)
        half += [a, d, lv, p, r]
    return ops + half


@case
def k_circle():
    """The log helper's circle (tenth draft 9a6633dc). Members may add; M and N are plain
    members, the two halves beside each other. M adds B, B's first Devices with that join key, B
    leaves, beside it O promotes B with B's keys, B (having seen both) removes N; the same with N,
    C and M. If M's Add stands, B's Leave counts, B is out, N's Add stands ... and if it doesn't,
    B is an admin, N is removed ... Two states under V10; one with either form of the cure."""
    ops = _circle()
    res = {}
    for name, kc in (("V10", K.V10), ("narrow", replace(K.V10, l3="narrow")), ("wide", replace(K.V10, l3="wide"))):
        states, g = run(ops, kcfg=kc, quiet=True)
        res[name] = states
        print(f"    {name}: {len(states)} state(s): " + " | ".join(describe(S) for S, _ in states))
    assert len(res["V10"]) == 2, "the circle should give two states under V10"
    for name in ("narrow", "wide"):
        assert len(res[name]) == 1
        S = res[name][0][0]
        assert S.roles.get("B") == "admin" and S.roles.get("C") == "admin" and "M" not in S.roles \
            and "N" not in S.roles


@case
def k_thief_revokes_first():
    """Orch's: a thief with the owner's phone O1 (and the passphrase, which a revocation needs)
    revokes O2 first. O2's revocation of O1 has seen that, so it names nothing, and the thief
    removes A. O restores a new phone O3 (a session tells its key, the manifest names it) and
    revokes O1 from there: the thief's acts after that are void. The thief answers with a
    revocation of O3 dated back to before O3's: it counts by what it has seen, so O3 is revoked as
    well, and so is every new phone of O's in the same way. Shows how far it goes in the model
    (V10 with the narrow cure, a revoked device's Leave without effect, beside)."""
    kc = replace(K.V10, l3="narrow", leave_revoked="beside", against_effect=True)
    ops, last = base()
    r2 = op("O", "O1", "Devices", [last], keys=(), revoke="O2", join=None)        # the thief
    r1 = op("O", "O2", "Devices", [r2], keys=(), revoke="O1", join=None)          # too late
    ra = op("O", "O1", "Remove", [r1], member="A")                                 # the thief
    sess = {("O", "O3"): T("O3")}
    S, st, g = one(ops + [r2, r1, ra], kcfg=kc, sessions=sess, quiet=True)
    print(f"    after O2's late revocation: {describe(S)}")
    assert "A" not in S.roles
    r3 = op("O", "O3", "Devices", [ra], keys=lst("O3"), revoke="O1", join=None)    # O, restored
    rb = op("O", "O1", "Remove", [r3], member="B")                                 # thief, after
    S2, st2, _ = one(ops + [r2, r1, ra, r3, rb], kcfg=kc, sessions=sess, quiet=True)
    print(f"    O3 revokes O1, the thief removes B after it: {describe(S2)}")
    assert "B" in S2.roles
    r4 = op("O", "O1", "Devices", [ra], nonce=4, keys=(), revoke="O3", join=None)  # thief, dated back
    rd = op("O", "O3", "Remove", [r3, r4], member="D")                             # O3 acts
    S3, st3, _ = one(ops + [r2, r1, ra, r3, rb, r4, rd], kcfg=kc, sessions=sess, quiet=True)
    print(f"    the thief revokes O3 dated back; O3 removes D: {describe(S3)}")
    assert "D" in S3.roles, "found: O3's acts are void, too"


def main():
    global KC
    args = sys.argv[1:]
    if args and args[0] in ("--v9", "--v10", "--v11"):
        KC = {"--v9": K.V9, "--v10": K.V10, "--v11": K.V11}[args[0]]
        args = args[1:]
    names = args or list(CASES)
    fails = 0
    for n in names:
        print(f"\n== {n}: {' '.join(CASES[n].__doc__.split())}")
        try:
            CASES[n]()
        except AssertionError as e:
            fails += 1
            print(f"  FAILED {e!r}")
        sys.stdout.flush()
    print(f"\n{len(names)} cases, {fails} failures, readings {KC}")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
