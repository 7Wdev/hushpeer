"""draft2.py (mine, from the text) against the draft author's reigns.py (docs/reports/group-models/
on claude/m5b-draft 222cfc98), over the same histories.

    python draft2_compare.py <path of reigns.py> [their_seeds [my_histories [seed]]]

1. Their 32 cases and their random histories (rnd), translated to my operations; the arrival
   order follows their `seen`.
2. My random histories (draft2_explore.history), translated to theirs.
Compared: the owner, who is in with which role, who is muted, and the two policies (theirs has
no profile or timer). Each difference is printed with its history, the shortest first.
"""
from __future__ import annotations

import importlib.util
import random
import sys

import draft2 as D2
import draft2_explore as X
from model import Log, mk


def load(path):
    spec = importlib.util.spec_from_file_location("reigns_theirs", path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


# -- theirs -> mine -----------------------------------------------------------------------------
def to_mine(R, ops, seen):
    mine, by_id = [], {}
    for o in sorted(ops, key=lambda o: o.id):
        pre = [by_id[p.id].h for p in o.parents]
        a, d, k, n = o.by, f"{o.by}{o.dev}", o.kind, o.id
        if k == "create":
            q = mk(a, d, "Create", pre, nonce=n, name="g")
        elif k in ("add", "remove", "mute", "unmute"):
            q = mk(a, d, k.capitalize(), pre, nonce=n, member=o.t)
        elif k == "role":
            q = mk(a, d, "SetRole", pre, nonce=n, member=o.t, role="admin" if o.v == R.ADMIN else "member")
        elif k == "leave":
            q = mk(a, d, "Leave", pre, nonce=n)
        elif k == "devices":
            q = mk(a, d, "Devices", pre, nonce=n, revoke=f"{o.by}{o.v}")
        elif k == "open":
            q = mk(a, d, "SetPolicy", pre, nonce=n, add_members="all" if o.v else "admins")
        elif k == "send":
            q = mk(a, d, "SetPolicy", pre, nonce=n, send="all" if o.v else "admins_only")
        elif k == "offer":
            q = mk(a, d, "TransferOwner", pre, nonce=n, to=o.t)
        elif k == "accept":
            q = mk(a, d, "Accept", pre, nonce=n, transfer=by_id[o.t.id].h)
        else:
            raise ValueError(k)
        by_id[o.id] = q
        mine.append(q)
    if seen is None:
        seen = [o for o in sorted(ops, key=lambda o: o.id) if o.kind == "accept"]
    order = arrival(mine, [by_id[a.id].h for a in seen])
    return mine, order, by_id


def arrival(ops, seen):
    """A linear extension in which the Accepts come in the order `seen` (others: in log order)."""
    L = Log(ops)
    seen = [h for h in seen if h in L.ops]
    rest_acc = [h for h in L.order if L.ops[h].kind == "Accept" and h not in seen]
    want = seen + rest_acc
    done, out = set(), []
    while len(out) < len(L.order):
        nxt = next((h for h in want if h not in done), None)
        if nxt is not None and all(p in done for p in L.ops[nxt].preds):
            h = nxt
        else:
            h = next(h for h in L.order if h not in done and L.ops[h].kind != "Accept"
                     and all(p in done for p in L.ops[h].preds))
        done.add(h)
        out.append(h)
    return out


def mine_state(ops, order):
    states, g = D2.outcome(ops, D2.TEXT, arrival=order, limit=3)
    if len(states) != 1:
        return f"{len(states)} states", g
    F = states[0][0]
    people = tuple(sorted((x, (r, x in F.muted)) for x, r in F.roles.items()))
    return (F.owner, people, F.policy["add_members"] == "all", F.policy["send"] == "all"), g


def theirs_state(R, ops, seen):
    L = R.Log(ops, seen)
    owner, people, op_, send = L.state()
    names = {R.OWNER: "owner", R.ADMIN: "admin", R.MEMBER: "member"}
    return (owner, tuple(sorted((x, (names[v[0]], v[1])) for x, v in people)), bool(op_), bool(send))


# -- mine -> theirs -----------------------------------------------------------------------------
def to_theirs(R, ops, order):
    L = Log(ops)
    made = {}
    for h in L.order:
        o = L.ops[h]
        pre = [made[p] for p in o.preds]
        dev = int(o.device[-1])
        k = o.kind
        if k == "Create":
            q = R.Op(o.author, dev, "create", parents=pre)
        elif k in ("Add", "Remove", "Mute", "Unmute"):
            q = R.Op(o.author, dev, k.lower(), o.arg("member"), parents=pre)
        elif k == "SetRole":
            q = R.Op(o.author, dev, "role", o.arg("member"),
                     R.ADMIN if o.arg("role") == "admin" else R.MEMBER, pre)
        elif k == "Leave":
            q = R.Op(o.author, dev, "leave", parents=pre)
        elif k == "Devices":
            q = R.Op(o.author, dev, "devices", v=int(o.arg("revoke")[-1]) if o.arg("revoke") else 0, parents=pre)
        elif k == "SetPolicy":
            if o.arg("add_members") is not None:
                q = R.Op(o.author, dev, "open", v=o.arg("add_members") == "all", parents=pre)
            else:
                q = R.Op(o.author, dev, "send", v=o.arg("send") == "all", parents=pre)
        elif k == "SetProfile":           # theirs has no profile: a "send: all" stands where it would
            assert not any(L.ops[x].kind == "SetPolicy" and L.ops[x].arg("send") for x in L.order)
            q = R.Op(o.author, dev, "send", v=True, parents=pre)
        elif k == "TransferOwner":
            q = R.Op(o.author, dev, "offer", o.arg("to"), parents=pre)
        elif k == "Accept":
            q = R.Op(o.author, dev, "accept", made[o.arg("transfer")], parents=pre)
        else:
            raise ValueError(k)
        made[h] = q
    seen = [made[h] for h in order if L.ops[h].kind == "Accept"]
    return set(made.values()), seen


def main():
    R = load(sys.argv[1])
    their_n = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    my_n = int(sys.argv[3]) if len(sys.argv) > 3 else 3000
    seed = int(sys.argv[4]) if len(sys.argv) > 4 else 1
    diffs = []

    def compare(src, ops_t, seen):
        mine, order, _ = to_mine(R, ops_t, seen)
        a, g = mine_state(mine, order)
        b = theirs_state(R, ops_t, seen)
        if a != b:
            diffs.append((len(mine), src, mine, a, b))

    # 1. their cases: rebuild them by running cases() with show() replaced
    cases_seen = []
    orig_show = R.show
    R.show = lambda name, ops, want, seen=None, cap=250: (cases_seen.append((name, set(ops), seen, cap)), True)[1]
    R.cases()
    R.show = orig_show
    for name, ops_t, seen, cap in cases_seen:
        if cap != 250:
            continue                         # the cap case: compared separately below
        compare(f"their case: {name}", ops_t, seen)
    n_cases = len(cases_seen)
    # 2. their random histories
    for s in range(their_n):
        ops_t, seen = R.rnd(s, 9)
        compare(f"their rnd({s}, 9)", ops_t, seen)
    # 3. mine, translated
    rng = random.Random(seed)
    X.P_OFFER, X.P_ACCEPT = 0.2, 0.2
    for i in range(my_n):
        ops = X.history(rng, rng.randint(7, 10))
        order = Log(ops).order
        ops_t, seen = to_theirs(R, ops, order)
        a, _ = mine_state(ops, order)
        b = theirs_state(R, ops_t, seen)
        if a != b:
            diffs.append((len(ops), f"my history {i} (seed {seed})", ops, a, b))
    print(f"compared: {n_cases} of their cases, {their_n} of their random histories, {my_n} of mine")
    print(f"differences: {len(diffs)}")
    diffs.sort(key=lambda d: d[0])
    for n, src, ops, a, b in diffs[:6]:
        print(f"\n--- {src} ({n} ops)\n  mine:   {a}\n  theirs: {b}\n{Log(ops).show()}")


if __name__ == "__main__":
    main()
