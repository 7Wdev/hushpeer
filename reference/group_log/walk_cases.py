"""Cases for orch's simpler walk (walk.py).

    python walk_cases.py [name ...]
"""
from __future__ import annotations

import sys
from dataclasses import replace

import draft_cases as DC
import walk as W
from model import Log, mk
from walk import WTEXT

CASES = {}


def case(f):
    CASES[f.__name__] = f
    return f


chain, add, admin, describe = DC.chain, DC.add, DC.admin, DC.describe


def show(ops, readings):
    log = Log(ops)
    print(log.show())
    out = {}
    for name, cfg in readings:
        S, w = W.outcome(ops, cfg)
        out[name] = (S, w)
        rej = ",".join(log.label(h) for h in log.order if not w.status[h]) or "-"
        lst = ",".join(sorted(log.label(h) for h in w.void_list)) or "-"
        print(f"  {name:22} walks={w.restarts + 1} list[{lst}] rejected[{rej}] {describe(S)}")
    return out


REASONS = replace(WTEXT, list_mode="reasons")


@case
def list_grows_removed_admin():
    """Orch's doubt, confirmed. Admin A is removed by the owner. With a changed
    app A writes Remove(Y) with parents A chose: before its removal, but deep
    (C's three Adds), so that the walk reaches it late. Y's Add(Z), walked
    earlier, was found standing; A's Remove(Y) stands when walked (the owner's
    Remove(A) is not ready yet, since it has one ancestor more) and voids it:
    Y's Add goes on the list. Then the owner's Remove(A) voids A's op. Y's Add
    stays void, though nothing that stands is against it."""
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("A", "Y", "C"), *admin("A"))
    y1 = mk("Y", "Y1", "Add", [p0], member="Z")
    c1 = mk("C", "C1", "Add", [p0], member="W1")
    c2 = mk("C", "C1", "Add", [c1], member="W2")
    c3 = mk("C", "C1", "Add", [c2], member="W3")
    x = mk("A", "A1", "Remove", [c3], member="Y")          # late, forged
    e = mk("C", "C1", "Add", [c3], member="W4")
    k = mk("O", "O1", "Remove", [e, y1], member="A")
    out = show(ops + [y1, c1, c2, c3, x, e, k], [("list grows", WTEXT), ("entries with reasons", REASONS)])
    S, w = out["list grows"]
    assert "Z" not in S.roles and not w.status[x.h]
    assert "Z" in out["entries with reasons"][0].roles
    # without the late op, Z is in
    S0, _ = W.outcome(ops + [y1, c1, c2, c3, e, k])
    assert "Z" in S0.roles


@case
def list_grows_honest():
    """The same without anybody cheating: admin A removes member Y while the
    owner removes A. Y's Add, which the walk meets before A's Remove(Y), is
    void for good, although A's removal of Y is void."""
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("A", "Y", "C"), *admin("A"))
    y1 = mk("Y", "Y1", "Add", [p0], member="Z")
    c1 = mk("C", "C1", "Add", [p0], member="W1")
    x = mk("A", "A1", "Remove", [c1], member="Y")
    e = mk("C", "C1", "Add", [c1], member="W2")
    k = mk("O", "O1", "Remove", [e], member="A")
    out = show(ops + [y1, c1, x, e, k], [("list grows", WTEXT), ("entries with reasons", REASONS)])
    assert "Z" not in out["list grows"][0].roles and "Y" in out["list grows"][0].roles
    assert "Z" in out["entries with reasons"][0].roles


@case
def list_grows_revocation():
    """A late op takes away for good what the walk met before it, and rank 0
    is met first. A removed admin's forged Remove(Y) voids Y's revocation of
    its stolen phone Y2 (row "removes its author"). The forged op is void in
    the end, but the revocation stays on the list, so what Y2 writes later
    stands (here: an Add)."""
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("A", "Y", "C"), *admin("A"))
    rv = mk("Y", "Y1", "Devices", [p0], revoke="Y2", mv=2)
    c1 = mk("C", "C1", "Add", [p0], member="W1")
    x = mk("A", "A1", "Remove", [c1], member="Y")          # late, forged
    e = mk("C", "C1", "Add", [c1], member="W2")
    k = mk("O", "O1", "Remove", [e], member="A")
    thief = mk("Y", "Y2", "Add", [k], member="T")
    out = show(ops + [rv, c1, x, e, k, thief], [("list grows", WTEXT), ("entries with reasons", REASONS)])
    S, w = out["list grows"]
    assert not w.status[rv.h] and "T" in S.roles
    assert "T" not in out["entries with reasons"][0].roles


@case
def reasons_may_not_end():
    """Taking an entry off the list when its voider turns out void is no
    simple cure: it can go round. Shown only as the comparison reading; it ended
    on every random history tried (see walk_explore.py)."""
    print("  (see walk_explore.py: count of 'does not end' under list_mode=reasons)")


@case
def cut_future():
    """Cut voids "every operation of that account that isn't an ancestor of
    the Cut". Literally that includes all later ones: the owner cuts Y and
    removes Y, later adds Y again; Y's Leave years later is void, and so is
    everything Y gives."""
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("Y"))
    cut = mk("O", "O1", "Cut", [p0], member="Y")
    rm = mk("O", "O1", "Remove", [cut], member="Y")
    back = mk("O", "O1", "Add", [rm], member="Y")
    ya = mk("Y", "Y1", "Add", [back], member="Z")
    out = show(ops + [cut, rm, back, ya], [("future (literal)", WTEXT),
                                            ("concurrent only", replace(WTEXT, cut="concurrent"))])
    assert "Z" not in out["future (literal)"][0].roles
    assert "Z" in out["concurrent only"][0].roles


@case
def cut_without_remove():
    """A Cut needn't come with a Remove: the account stays a member whose every
    later op is void, including its Leave. It can't leave."""
    ops, p0 = chain(*add("Y"))
    cut = mk("O", "O1", "Cut", [p0], member="Y")
    lv = mk("Y", "Y1", "Leave", [cut])
    out = show(ops + [cut, lv], [("text", WTEXT)])
    assert "Y" in out["text"][0].roles


@case
def cut_against_late_ops():
    """What Cut is for: a removed admin's late ops with old parents. Remove +
    Cut voids them whatever the walk order, and then nothing they voided...
    except what went on the list before the Cut was walked."""
    ops, p0 = chain(("SetPolicy", dict(add_members="all")), *add("A", "Y", "C"), *admin("A"))
    y1 = mk("Y", "Y1", "Add", [p0], member="Z")
    c1 = mk("C", "C1", "Add", [p0], member="W1")
    c2 = mk("C", "C1", "Add", [c1], member="W2")
    x = mk("A", "A1", "Remove", [c2], member="Y")
    e = mk("C", "C1", "Add", [c2], member="W3")
    k = mk("O", "O1", "Remove", [e], member="A")
    cut = mk("O", "O1", "Cut", [k], member="A")
    out = show(ops + [y1, c1, c2, x, e, k, cut], [("text", WTEXT)])
    assert "Z" not in out["text"][0].roles          # the Cut comes too late for Y's Add


@case
def gave_or_all():
    """"Voids what it gave (Add, promotions), never its Remove or Mute": what of
    the rest? The group is read-only and H is muted. The owner's stolen phone
    O2 reopens the group, unmutes H and renames it; the owner revokes O2.
    Under "gave" all three stand. (A transfer needs the passphrase, §6.6.)"""
    ops, p0 = chain(*add("H"), ("SetPolicy", dict(send="admins_only")),
                    ("Mute", dict(member="H", cutoff=0)))
    op = mk("O", "O2", "SetPolicy", [p0], send="all")
    un = mk("O", "O2", "Unmute", [p0], member="H")
    sp = mk("O", "O2", "SetProfile", [p0], name="stolen")
    rv = mk("O", "O1", "Devices", [p0], revoke="O2", mv=2)
    out = show(ops + [op, un, sp, rv], [("gave (literal)", WTEXT),
                                         ("all but restrictions", replace(WTEXT, gave="all_but_restrictions"))])
    S = out["gave (literal)"][0]
    assert S.policy["send"] == "all" and "H" not in S.muted and S.profile["name"] == "stolen"
    S2 = out["all but restrictions"][0]
    assert S2.policy["send"] == "admins_only" and "H" in S2.muted


# --------------------------------------------------------------------------
# F1 to F7 of the draft, again

@case
def f_cases_again():
    """The draft's cases under the walk, side by side with the draft."""
    import draft as D
    rows = []

    def both(name, ops, check):
        Sd, _, _ = D.outcome(ops)
        Sw, w = W.outcome(ops)
        ok = check(Sw, w)
        rows.append((name, DC.describe(Sd), DC.describe(Sw), ok))

    # F2: same-rank look-ahead (admin B promotes X; X acts; admin A removes X)
    ops, last = chain(*add("A", "B", "X"), *admin("A", "B"))
    p = mk("B", "B1", "SetRole", [last], member="X", role="admin")
    xo = mk("X", "X1", "SetProfile", [p], name="by X")
    a0 = mk("A", "A1", "SetProfile", [last], picture="a")
    r = mk("A", "A1", "Remove", [a0], member="X")
    both("F2 same rank", ops + [p, xo, a0, r],
         lambda S, w: S.profile["name"] != "by X")
    both("F2 admin removes new admin", ops + [p, xo, a0, r],
         lambda S, w: not S.flags)
    # F3: Leave with old parents against a later revocation
    ops, last = chain(*add("D"))
    later = mk("O", "O1", "SetProfile", [last], name="later")
    lv = mk("D", "D1", "Leave", [last])
    rv = mk("D", "D2", "Devices", [later], revoke="D1", mv=2)
    both("F3 Leave vs revocation", ops + [later, lv, rv], lambda S, w: w.status[rv.h])
    r1 = mk("D", "D1", "Devices", [last], revoke="D2", mv=2)
    r2 = mk("D", "D2", "Devices", [later], revoke="D1", mv=3)
    both("F3 two revocations", ops + [later, r1, r2], lambda S, w: S.revoked == {"D1"})
    # F4: owner after an admin
    ops, last = chain(*add("A", "C"), *admin("A"))
    dm = mk("O", "O1", "SetRole", [last], member="A", role="member")
    ra = mk("A", "A2", "Remove", [last], member="C")
    ro = mk("O", "O1", "Remove", [dm, ra], member="C")
    both("F4 owner's Remove after admin's", ops + [dm, ra, ro], lambda S, w: "C" not in S.roles)
    ops, last = chain(*add("A"), *admin("A"))
    az = mk("A", "A1", "Add", [last], member="Z")
    pz = mk("O", "O1", "SetRole", [az], member="Z", role="admin")
    both("F4 owner promotes admin's add", ops + [az, pz], lambda S, w: S.roles.get("Z") == "admin")
    dm = mk("O", "O2", "SetRole", [last], member="A", role="member")
    both("F4 void Add revived", ops + [dm, az, pz], lambda S, w: "Z" not in S.roles)
    # F5: SetRole as Add
    ops, last = chain(*add("C"))
    for n in range(40):
        lv = mk("C", "C2", "Leave", [last], nonce=n)
        pr = mk("O", "O1", "SetRole", [last], member="C", role="admin")
        if Log(ops + [lv, pr]).pos[lv.h] < Log(ops + [lv, pr]).pos[pr.h]:
            break
    both("F5 left member promoted", ops + [lv, pr], lambda S, w: "C" not in S.roles)
    ops, last = chain(*add("A", "X"), *admin("A"))
    rm = mk("O", "O1", "Remove", [last], member="X")
    pr = mk("A", "A1", "SetRole", [last], member="X", role="admin")
    both("F5 owner's removal held", ops + [rm, pr], lambda S, w: "X" not in S.roles)
    # F6: transfers
    ops, last = chain(*add("A"), *admin("A"))
    t = mk("O", "O2", "TransferOwner", [last], to="A")
    m = mk("O", "O1", "Mute", [last], member="A", cutoff=0)
    both("F6 unaccepted transfer", ops + [t, m], lambda S, w: "A" in S.muted)
    ops, last = chain(*add("Y", "Z"))
    t1 = mk("O", "O1", "TransferOwner", [last], to="Y")
    t2 = mk("O", "O1", "TransferOwner", [t1], to="Z")
    a1 = mk("Y", "Y1", "Accept", [t1], transfer=t1.h)
    a2 = mk("Z", "Z1", "Accept", [t2], transfer=t2.h)
    both("F6 second transfer before Accept (open)", ops + [t1, t2, a1, a2], lambda S, w: None)
    t2b = mk("O", "O2", "TransferOwner", [last], to="Z")
    s1 = mk("Y", "Y1", "Seen", [t1], transfer=t1.h)
    s2 = mk("Z", "Z1", "Seen", [t2b], transfer=t2b.h)
    a2b = mk("Z", "Z1", "Accept", [s2], transfer=t2b.h)
    a1b = mk("Y", "Y1", "Accept", [s1], transfer=t1.h)
    both("F6 Seen tie (open)", ops + [t1, t2b, s1, s2, a1b, a2b], lambda S, w: None)
    ops, last = chain(*add("A", "D"), *admin("A"))
    m = mk("A", "A1", "Mute", [last], member="D", cutoff=0)
    t = mk("O", "O2", "TransferOwner", [last], to="D")
    acc = mk("D", "D1", "Accept", [t], transfer=t.h)
    both("F6 admin's Mute stops transfer", ops + [m, t, acc], lambda S, w: S.owner == "D")
    # F7
    ops, last = chain(*add("A", "C"), *admin("A"))
    for n in range(40):
        ro = mk("O", "O1", "SetPolicy", [last], send="admins_only")
        am = mk("A", "A1", "SetPolicy", [last], nonce=n, add_members="all")
        if Log(ops + [ro, am]).pos[ro.h] < Log(ops + [ro, am]).pos[am.h]:
            break
    both("F7 by field", ops + [ro, am], lambda S, w: S.policy["send"] == "admins_only")
    for n in range(40):
        ro = mk("O", "O1", "SetPolicy", [last], send="admins_only")
        op = mk("A", "A1", "SetPolicy", [last], nonce=n, send="all")
        if Log(ops + [ro, op]).pos[ro.h] < Log(ops + [ro, op]).pos[op.h]:
            break
    both("F7 admins_only beats all", ops + [ro, op], lambda S, w: S.policy["send"] == "admins_only")
    bad = 0
    for name, d, w, ok in rows:
        mark = {True: "fixed", False: "STILL WRONG", None: "open"}[ok]
        bad += ok is False
        print(f"  {name:38} {mark}\n      draft: {d}\n      walk : {w}")
    CASES_RESULT["f"] = rows


CASES_RESULT = {}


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
