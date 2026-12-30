"""The rules of a group's log, fifth draft (docs/spec/M5b-groups.md, 6.3), as a small model.
   python reigns.py              the cases (H1 to H10 are those of 6.4)
   python reigns.py N [first]    and N random histories: is there exactly one solution, and what can late operations do?
Not product code. Signatures and keys aren't in it: an operation's author is taken as given."""
import random, sys, itertools
OWNER, ADMIN, MEMBER, OUT = 3, 2, 1, 0
FREE = ("create", "devices", "offer", "accept", "leave")              # level 0, never void
class Op:
    n = 0
    def __init__(s, by, dev, kind, t=None, v=None, parents=()):
        s.by, s.dev, s.kind, s.t, s.v, s.parents = by, dev, kind, t, v, tuple(parents)
        Op.n += 1; s.id = Op.n; s.anc = frozenset().union(*[p.anc | {p} for p in parents]) if parents else frozenset()
        s.depth = 1 + max([p.depth for p in parents], default=0); s.key = (s.depth, hash((s.id * 2654435761) % 2**32))
    def __hash__(s): return s.id                                        # so that a seed gives the same history every time
    def __repr__(s): return f"{s.by}{s.dev} {s.kind}({s.t if not isinstance(s.t, Op) else '#%d' % s.t.id}{'' if s.v is None else ',%s' % s.v})#{s.id}<{','.join(str(p.id) for p in s.parents)}>"
def beside(a, b): return a is not b and a not in b.anc and b not in a.anc
class Log:
    """ops: a set closed under parents. seen: the accepts in the order in which this app got them."""
    def __init__(s, ops, seen=None, cap=250):
        s.ops = sorted(ops, key=lambda o: o.id); s.cap = cap; s.cache = {}
        gone = lambda o: any(d.kind == "devices" and d.by == o.by and d.v == o.dev for d in o.anc)      # its device was revoked, and it knew
        acc = [o for o in (seen if seen is not None else s.ops) if o.kind == "accept" and o in ops and o.t.kind == "offer" and o.t in o.anc and o.t.t == o.by and not gone(o) and not gone(o.t)]
        # a reign: (its owner, the one before). starts[i]: the accepts that start it. The first accept that came says only who is next
        s.reigns = [(next(o for o in s.ops if o.kind == "create").by, None)]; s.starts = [None]
        while True:
            i = len(s.reigns) - 1; now = s.reigns[-1][0]
            of = [a for a in acc if a.t.by == now and s.sees(a.t, i)]
            if not of: break
            nxt = {a for a in of if a.by == of[0].by}
            if nxt and now == of[0].by: nxt = {a for a in nxt if a.t is of[0].t}                # withdrawn: each by itself
            s.reigns.append((of[0].by, now)); s.starts.append(nxt)
        for i in range(len(s.reigns) - 2, 0, -1): s.starts[i] = {x for x in s.starts[i] if any(x in a.t.anc for a in s.starts[i + 1])}      # from the last reign to the first: what the end hasn't seen is no start any more
        s.ends = [{a.t for a in st} if st else set() for st in s.starts[1:]] + [set()]          # the offers that ended reign i
        s.reign = {o: max(i for i in range(len(s.reigns)) if s.sees(o, i)) for o in s.ops}
        s.dev = [o for o in s.ops if o.kind == "devices"]
        s.by_t = {}
        for o in s.ops:
            if o.kind in ("add", "remove", "mute", "unmute", "role"): s.by_t.setdefault(o.t, []).append(o)
            if o.kind == "leave": s.by_t.setdefault(o.by, []).append(o)
        s.level = {}
    def sees(s, o, i): return i == 0 or any(a in o.anc or a is o for a in s.starts[i])
    def as_owner(s, o): return o.by == s.reigns[s.reign[o]][0]
    # --- one person, from a set of standing operations
    def about(s, x, st, k, lv):
        """start value and the operations about x that remain"""
        j = max((i for i in range(k + 1) if x in s.reigns[i]), default=None)
        start = OUT if j is None else MEMBER if s.reigns[j][0] == x else ADMIN
        ops = [o for o in s.by_t.get(x, ()) if o in st and (j is None or s.sees(o, j)) and not (o.kind == "leave" and s.as_owner(o))]
        own = [o for o in ops if o.kind != "leave" and lv(o) == 1]
        ops = [o for o in ops if o.kind == "leave" or lv(o) != 2 or not any(beside(o, q) for q in own)]
        pro = [o for o in ops if o.kind == "role" and o.v == ADMIN]
        return start, [o for o in ops if not (o.kind in ("remove", "mute") and lv(o) == 2 and any(beside(o, q) for q in pro))]
    def person(s, x, st, k, lv):
        if s.reigns[k][0] == x: return OWNER, False
        start, ops = s.about(x, st, k, lv)
        last = lambda os: [o for o in os if not any(o in q.anc for q in os)]
        ends = [o for o in ops if o.kind in ("remove", "leave")]
        mem = last([o for o in ops if o.kind in ("add", "remove", "leave") or (o.kind == "role" and o.v == ADMIN)])
        if (any(o in ends for o in mem)) if mem else start == OUT: return OUT, False
        rl = last([o for o in ops if o.kind == "role" and all(e in o.anc for e in ends)])
        role = (ADMIN if all(o.v == ADMIN for o in rl) else MEMBER) if rl else MEMBER if ends else max(start, MEMBER)
        mu = last([o for o in ops if o.kind in ("mute", "unmute") and not any(o in e.anc for e in ends)])
        return role, any(o.kind == "mute" for o in mu)
    def people(s, st, k, lv):
        r = {x: s.person(x, st, k, lv) for x in set(s.by_t) | {y for i in range(k + 1) for y in s.reigns[i] if y}}
        r = {x: v for x, v in r.items() if v[0]}
        if len(r) > s.cap:                                               # full: owner, admins, then by who added them, then by their first standing word
            def rank(x):
                a = [(lv(o), o.key) for o in s.about(x, st, k, lv)[1] if o.kind == "add" or (o.kind == "role" and o.v == ADMIN)]
                return (-r[x][0], min(a, default=(0, (0, 0))))
            room = sorted(r, key=rank); r = {x: r[x] for i, x in enumerate(room) if i < s.cap or r[x][0] >= ADMIN}
        return r
    def policy(s, st, lv, field, dflt, strict):
        os = [o for o in st if o.kind == field]; os = [o for o in os if not any(o in q.anc for q in os)]
        return dflt if not os else strict if any(o.v == strict for o in os) else os[0].v
    # --- does o stand, given the others? (the equation)
    def right(s, o, st, lv, L):
        if o.t == o.by or L is None: return False
        if L == 1: return True
        if L == 2:
            if o.kind == "role" and o.v != ADMIN: return False
            if o.kind == "add" or o.kind in ("open", "send"): return True
            return s.person(o.t, st & o.anc, s.reign[o], lv)[0] < ADMIN
        return o.kind == "add" and s.policy(st & o.anc, lv, "open", False, False)
    def counts(s, r, st, lv):
        """an act by an admin counts unless the owner's word, a promotion or a reign stands beside it"""
        if lv(r) == 1: return True
        for i, (new, old) in enumerate(s.reigns):
            if i and r.t == new and not any(r in t.anc for t in s.ends[i - 1]) and not s.sees(r, i): return False
        o1 = [q for q in s.by_t.get(r.t, ()) if q in st and q.kind != "leave" and lv(q) == 1]
        if any(beside(q, r) for q in o1): return False
        return not any(q in st and q.kind == "role" and q.v == ADMIN and beside(q, r) and not (lv(q) == 2 and any(beside(q, z) for z in o1)) for q in s.by_t.get(r.t, ()))
    def stands(s, o, st, lv):
        if o.kind in FREE: return True
        L = lv(o)
        if not s.right(o, st, lv, L): return False
        rev = [d for d in s.dev if d.by == o.by and d.v == o.dev and o not in d.anc]
        end = s.ends[s.reign[o]] if L == 1 else ()
        if end and not any(o in t.anc for t in end): return False         # the reign was over
        acts = list(end) if L == 1 else [r for r in s.by_t.get(o.by, ()) if r in st and r.kind in ("remove", "mute", "role") and r.v != ADMIN and lv(r) is not None and lv(r) < L and s.counts(r, st, lv)]
        settled = lambda v: any(o in r.anc and v not in r.anc for r in acts)
        if any(not settled(d) for d in rev): return False
        if L == 1: return True
        if o.kind == "add" or (o.kind == "role" and o.v == ADMIN):
            if any(l.kind == "leave" and l.by == o.by and beside(l, o) and not s.as_owner(l) and not settled(l) for l in s.by_t.get(o.by, ())): return False
        if any(beside(r, o) for r in acts): return False
        return not (L == 3 and any(p.kind == "open" and p.v is False and p in st and beside(p, o) for p in s.ops))
    def lv_of(s, st):
        memo = {}
        def lv(o):
            if o not in memo:
                memo[o] = 1 if s.as_owner(o) else {ADMIN: 2, MEMBER: 3}.get(s.people(st & o.anc, s.reign[o], lv).get(o.by, (OUT,))[0])
            return memo[o]
        return lv
    # --- the walk: level by level, parents first
    def walk(s):
        st = {o for o in s.ops if o.kind in FREE}; level = {}
        lv = level.get
        rest = [o for o in s.ops if o.kind not in FREE]
        for o in rest:
            if s.as_owner(o):
                level[o] = 1
                if s.stands(o, st, lv): st.add(o)
        rest = [o for o in rest if o not in level]
        for o in rest:
            if s.person(o.by, st & o.anc, s.reign[o], lv)[0] == ADMIN:
                level[o] = 2
                if s.stands(o, st, lv): st.add(o)
        for o in rest:
            if o not in level:
                level[o] = 3 if s.people(st & o.anc, s.reign[o], lv).get(o.by, (OUT,))[0] == MEMBER else None
                if s.stands(o, st, lv): st.add(o)
        s.st, s.lv = frozenset(st), lv
        return s.st
    def state(s, st=None, lv=None):
        if st is None: st, lv = s.walk(), s.lv
        k = len(s.reigns) - 1; p = s.people(st, k, lv)
        return (s.reigns[k][0], tuple(sorted(p.items())), s.policy(st, lv, "open", False, False), s.policy(st, lv, "send", True, False))
    def solutions(s):
        """every set of standing operations that agrees with itself; no order, no levels one after the other"""
        fix = frozenset(o for o in s.ops if o.kind in FREE); var = [o for o in s.ops if o.kind not in FREE]; out = []
        for bits in itertools.product((True, False), repeat=len(var)):
            st = fix | {o for o, b in zip(var, bits) if b}; lv = s.lv_of(st)
            if all(s.stands(o, st, lv) == (o in st) for o in var): out.append(st)
        return out
# ---------------------------------------------------------------- cases
def base(*who, admins=()):
    h = Op("O", 1, "create"); ops = {h}
    for w in who: h = Op("O", 1, "add", w, parents=[h]); ops.add(h)
    for a in admins: h = Op("O", 1, "role", a, ADMIN, [h]); ops.add(h)
    return ops, h
def show(name, ops, want, seen=None, cap=250):
    L = Log(ops, seen, cap); s = L.state(); n = len(L.solutions()) if len(ops) < 20 else "-"
    r = {x: {OWNER: "owner", ADMIN: "admin", MEMBER: "member"}[v[0]] + ("/muted" if v[1] else "") for x, v in s[1]}
    ok = n in (1, "-") and want(r); print(f"{'ok  ' if ok else 'BAD '} {name:88} {r if not ok else ''}{'' if n in (1, '-') else ' solutions %s' % n}"); return ok
def cases():
    R = []; T = lambda *a, **k: R.append(show(*a, **k))
    def give(h, a, b, da=1, db=1):
        t = Op(a, da, "offer", b, parents=[h] if isinstance(h, Op) else h); return t, Op(b, db, "accept", t, parents=[t])
    # --- what the text of 9223857 got wrong
    ops, h = base("A", admins="A"); ad = Op("A", 1, "add", "D", parents=[h]); rm = Op("O", 2, "remove", "A", parents=[h]); t, a = give(ad, "O", "D")
    T("H1 one device of the owner removes A, the other gives the group to D, whom A had added", ops | {ad, rm, t, a}, lambda r: r.get("D") == "owner" and r.get("A") == "admin")
    ops, h = base("D", "V"); t, a = give(h, "O", "D"); t2, a2 = give(a, "D", "O"); rv = Op("O", 1, "remove", "V", parents=[a2]); t3, a3 = give(rv, "O", "D")
    T("H2 O to D, back to O, who removes V", ops | {t, a, t2, a2, rv}, lambda r: r == {"O": "owner", "D": "admin"})
    T("H2 ... and to D again", ops | {t, a, t2, a2, rv, t3, a3}, lambda r: r == {"D": "owner", "O": "admin"})
    ops, h = base("D", "E"); t1, a1 = give(h, "O", "D"); t2, a2 = give(t1, "O", "E"); e = Op("E", 1, "remove", "D", parents=[a2])
    T("H3 offered to D, then to E, who takes it; D takes the old offer later", ops | {t1, t2, a2, e, a1}, lambda r: r == {"E": "owner", "O": "admin"}, seen=[a2, a1])
    ops, h = base("D", "V"); old = h; t, a = give(h, "O", "D"); ro = Op("D", 1, "remove", "O", parents=[a]); g = ops | {t, a, ro}
    T("H4 O, removed since, revokes the phone that gave the group away, dated back", g | {Op("O", 2, "devices", v=1, parents=[old])}, lambda r: r == {"D": "owner", "V": "member"})
    ops, h = base("D", "E"); t, a = give(h, "O", "D"); t2, a2 = give(a, "D", "E")
    T("H4 the owner in between leaves, dated back to before the accept", ops | {t, a, t2, a2, Op("D", 2, "leave", parents=[t])}, lambda r: r.get("E") == "owner")
    ops, h = base("D", "M"); t, a = give(h, "O", "D"); de = Op("D", 1, "role", "O", MEMBER, [a]); ro = Op("D", 1, "remove", "O", parents=[a]); ra = Op("D", 1, "add", "O", parents=[ro])
    T("H5 the new owner takes the old one's admin role", ops | {t, a, de}, lambda r: r.get("O") == "member")
    T("H5 the old owner, removed and added again, is a member", ops | {t, a, ro, ra}, lambda r: r.get("O") == "member")
    T("H5 the old owner is still in after giving it away", ops | {t, a}, lambda r: r.get("O") == "admin")
    ops, h = base("A", "V", "X", admins="A"); old = h; rv = Op("A", 1, "remove", "V", parents=[h]); ay = Op("A", 1, "add", "Y", parents=[rv]); ra = Op("O", 1, "remove", "A", parents=[ay]); g = ops | {rv, ay, ra}
    T("H6 a removed admin revokes a device of theirs, dated back: V stays out, Y in", g | {Op("A", 2, "devices", v=1, parents=[old])}, lambda r: "V" not in r and "Y" in r)
    T("H6 a removed admin leaves, dated back: Y stays in", g | {Op("A", 2, "leave", parents=[old])}, lambda r: "V" not in r and "Y" in r)
    ops, h = base("D"); m = Op("O", 1, "mute", "D", parents=[h]); t, a = give(m, "O", "D")
    T("H7 somebody muted becomes the owner", ops | {m, t, a}, lambda r: r.get("D") == "owner")
    ops, h = base("A", "X", admins="A"); m = Op("O", 1, "mute", "X", parents=[h]); r1 = Op("A", 1, "remove", "X", parents=[m]); p = Op("O", 1, "role", "X", ADMIN, [m])
    T("H8 X is muted; A removes X while the owner promotes X: X is a muted admin", ops | {m, r1, p}, lambda r: r.get("X") == "admin/muted")
    ops, h = base("A", "D", admins="A"); h = Op("O", 1, "open", v=True, parents=[h]); ops.add(h); r1 = Op("A", 1, "remove", "D", parents=[h]); z = Op("D", 1, "add", "Z", parents=[h]); b = Op("O", 1, "add", "D", parents=[r1, z]); t, a = give(b, "O", "D")
    T("H9 D was removed once while adding Z; D becoming the owner doesn't bring Z in", ops | {r1, z, b, t, a}, lambda r: "Z" not in r and r["D"] == "owner")
    ops, h = base("M", "N"); h = Op("O", 1, "open", v=True, parents=[h]); ops.add(h); g = set(ops)
    for x, by, victim in (("X", "M", "N"), ("Y", "N", "M")):
        p = Op("O", 1, "role", x, ADMIN, [h]); q = Op("O", 2, "remove", x, parents=[h]); z = Op(by, 1, "add", x, parents=[q]); g |= {p, q, z, Op(x, 1, "remove", victim, parents=[z, p])}
    T("H10 promoted and removed at once by the owner's two devices, added again by members", g, lambda r: r == {"O": "owner", "M": "member", "N": "member", "X": "member", "Y": "member"})
    ops, h = base("D"); t, a = give(h, "O", "D"); t2, a2 = give(t, "O", "O"); T("an offer withdrawn by one to oneself", ops | {t, t2, a2, a}, lambda r: r == {"O": "owner", "D": "member"}, seen=[a2, a])
    # --- orch's findings, and those of the first draft
    ops, h = base("A", "M", admins="A"); l = Op("A", 1, "leave", parents=[h]); la = Op("A", 1, "remove", "M", parents=[h]); z = Op("A", 1, "add", "Z", parents=[h]); y = Op("A", 1, "role", "Z", ADMIN, [z]); x = Op("Z", 1, "mute", "M", parents=[y])
    T("an admin who left lets a helper in, dated back: the helper gets nothing", ops | {l, z, y, x}, lambda r: r == {"O": "owner", "M": "member"})
    T("an admin who left removes M, dated back: counts until the owner removes them too", ops | {l, la}, lambda r: "M" not in r)
    T("... and then M is back (an owner's Remove does what Cut did)", ops | {l, la, Op("O", 1, "remove", "A", parents=[l])}, lambda r: "M" in r)
    ops, h = base("A", "M"); l = Op("A", 1, "leave", parents=[h]); T("who left with one phone can't come back by revoking it", ops | {l, Op("A", 2, "devices", v=1, parents=[h])}, lambda r: "A" not in r)
    ops, h = base("A", "V", admins="A"); rv = Op("A", 1, "remove", "V", parents=[h]); l = Op("A", 1, "leave", parents=[rv]); d = Op("A", 2, "devices", v=1, parents=[h]); c = Op("O", 1, "remove", "A", parents=[l])
    T("an admin who left takes back what they did, dated back: works until ...", ops | {rv, l, d}, lambda r: "V" in r)
    T("... the owner removes them too, which the owner's app does by itself", ops | {rv, l, c, d}, lambda r: "V" not in r)
    ops, h = base("A", "B", "M", admins="AB"); T("two admins can't remove each other", ops | {Op("A", 1, "remove", "B", parents=[h]), Op("B", 1, "remove", "A", parents=[h])}, lambda r: r["A"] == r["B"] == "admin")
    ops, h = base("A", "B", admins="A"); T("an admin removes B, dated back to before B's promotion", ops | {Op("O", 1, "role", "B", ADMIN, [h]), Op("A", 1, "remove", "B", parents=[h])}, lambda r: r["B"] == "admin")
    ops, h = base("A", "M", admins="A"); T("a revoked phone of an admin removes M, dated back", ops | {Op("A", 2, "devices", v=1, parents=[h]), Op("A", 1, "remove", "M", parents=[h])}, lambda r: "M" in r)
    T("the owner removes A, who acts beside it", ops | {Op("O", 1, "remove", "A", parents=[h]), Op("A", 1, "remove", "M", parents=[h]), Op("A", 1, "add", "Z", parents=[h])}, lambda r: r == {"O": "owner", "M": "member"})
    ops, h = base("A", "X", admins="A"); z = Op("A", 1, "add", "Z", parents=[h]); T("A adds Z, the owner makes Z an admin (F4)", ops | {z, Op("O", 1, "role", "Z", ADMIN, [z])}, lambda r: r["Z"] == "admin")
    ops, h = base("D", "M"); t, a = give(h, "O", "D"); t2, a2 = give(h, "O", "M"); g = ops | {t, a, t2, a2}
    T("two offers at once: an app that saw D's accept first", g, lambda r: r["D"] == "owner", seen=[a, a2]); T("two offers at once: an app that saw M's accept first", g, lambda r: r["M"] == "owner", seen=[a2, a])
    ops, h = base("A", "B", "X", admins="AB"); r1 = Op("O", 1, "remove", "A", parents=[h]); T("a removed admin added again is a member", ops | {r1, Op("B", 1, "add", "A", parents=[r1])}, lambda r: r["A"] == "member")
    ops, h = base("M", "Ra0"); h = Op("O", 1, "open", v=True, parents=[h]); ops.add(h); z1 = Op("M", 1, "add", "P", parents=[h]); z2 = Op("Ra0", 1, "add", "Q", parents=[h]); p1 = Op("O", 1, "role", "P", ADMIN, [z1]); p2 = Op("O", 2, "role", "Q", ADMIN, [z2])
    T("orch's circle of two promotions", ops | {z1, z2, p1, p2, Op("P", 1, "remove", "Ra0", parents=[p1]), Op("Q", 1, "open", v=False, parents=[p2])}, lambda r: r["P"] == r["Q"] == "admin")
    ops, h = base("A", admins="A"); adds = [Op("A", 1, "add", f"N{i}", parents=[h]) for i in range(4)]; adds2 = [Op("O", 1, "add", f"P{i}", parents=[h]) for i in range(4)]
    T("more join at once than there's room for (6)", ops | set(adds + adds2), lambda r: len(r) == 6 and r["A"] == "admin", cap=6)
    # --- the helper on the log: a group that changes hands again and again
    ops, h = base("D", "E", "X"); g = set(ops); tip = h; own = "O"; late = None
    for i, to in enumerate("DEODEO"):
        t, a = give(tip, own, to); g |= {t, a}
        if i == 0: late = Op("O", 1, "remove", "X", parents=[t]); g.add(late)
        tip, own = (Op(to, 1, "mute", "X", parents=[a, late]) if i == 2 else a), to; g.add(tip)
        T(f"changed hands {i + 1} times: {to} is the owner, and what O did after the first offer stays void", set(g), lambda r, to=to: r[to] == "owner" and "X" in r)
    # --- the reference's findings on the second draft (617560ce, its section 5)
    ops, h = base("D", "T"); d = Op("O", 2, "devices", v=1, parents=[h]); t, a = give(d, "O", "T"); T("an offer from a phone that knew it was revoked", ops | {d, t, a}, lambda r: r["O"] == "owner")
    d2 = Op("D", 2, "devices", v=1, parents=[h]); t, a = give(d2, "O", "D"); T("an accept from a phone that knew it was revoked", ops | {d2, t, a}, lambda r: r["O"] == "owner")
    ops, h = base("D", "X", "Y", "E"); t1 = Op("O", 1, "offer", "D", parents=[h]); t2 = Op("O", 2, "offer", "D", parents=[h]); a1 = Op("D", 1, "accept", t1, parents=[t1]); a2 = Op("D", 2, "accept", t2, parents=[t2]); g = ops | {t1, t2, a1, a2, Op("D", 1, "remove", "X", parents=[a1]), Op("D", 2, "remove", "Y", parents=[a2])}
    for sn in ([a1, a2], [a2, a1]): T(f"two offers to D, D's two devices accept one each, #{sn[0].id} came first", g, lambda r: r == {"D": "owner", "O": "admin", "E": "member"}, seen=sn)
    m = Op("D", 1, "remove", "X", parents=[a1]); t3, a3 = give(m, "D", "E"); late = Op("O", 1, "remove", "Y", parents=[h]); t4 = Op("O", 1, "offer", "D", parents=[late]); a4 = Op("D", 2, "accept", t4, parents=[t4])
    for sn in ([a1, a3, a4], [a4, a1, a3]): T(f"O and D, both owners of before, slip a second offer in, dated back, #{sn[0].id} came first", ops | {t1, a1, m, t3, a3, late, t4, a4}, lambda r: r == {"E": "owner", "D": "admin", "O": "admin", "Y": "member"}, seen=sn)
    ops, h = base("M", "N", "Q"); h2 = Op("O", 1, "open", v=True, parents=[h]); old = ops | {h2}; n = Op("O", 1, "add", "N2", parents=[h2]); z = Op("M", 1, "add", "Z", parents=[h2]); far = Op("M", 1, "add", "W", parents=[n])
    T("full: a member's Add, dated back, pushes out nobody whom the owner added", old | {n, z}, lambda r: "N2" in r and "Z" not in r, cap=5)
    ops, h = base("D", "M"); h = Op("O", 1, "open", v=True, parents=[h]); ops.add(h); t, a = give(h, "O", "D"); de = Op("D", 1, "role", "O", MEMBER, [a]); n = Op("D", 1, "add", "N", parents=[de])
    T("full: an owner of before, now a member, stays before who came later", ops | {t, a, de, n}, lambda r: set(r) == {"D", "M", "O"}, cap=3)
    ops, h = base("D", "X", "V", admins="X"); t = Op("O", 1, "offer", "D", parents=[h]); w = Op("O", 1, "offer", "O", parents=[t]); rv = Op("X", 1, "remove", "V", parents=[t]); wa = Op("O", 1, "accept", w, parents=[w, rv]); rx = Op("O", 1, "remove", "X", parents=[wa]); av = Op("O", 1, "add", "V", parents=[rx]); a = Op("D", 1, "accept", t, parents=[t])
    T("the offer's withdrawal was signed with it; O takes it back, acts, and D accepts months later", ops | {t, w, rv, wa, rx, av, a}, lambda r: r == {"O": "owner", "D": "member", "V": "member"}, seen=[wa, a])
    print(f"{sum(R)} of {len(R)} cases as they should be"); return all(R)
# ---------------------------------------------------------------- random
KINDS = ["add"] * 5 + ["remove"] * 4 + ["role"] * 5 + ["mute", "unmute", "leave", "devices", "open", "open", "send", "offer", "offer", "offer"] + ["accept"] * 9
def rnd_op(g, acc, view, who, dev, kind=None):
    heads = [o for o in view if not any(o in q.anc for q in view)]; heads = heads if len(heads) <= 8 else g.sample(heads, 8)
    k = kind or g.choice(KINDS); t = g.choice([a for a in acc if a != who]); v = None
    if k == "role": v = g.choice([ADMIN, ADMIN, MEMBER])
    if k in ("open", "send"): t, v = None, g.random() < .6
    if k == "devices": t, v = None, 3 - dev
    if k == "leave": t = None
    if k == "accept":
        of = [o for o in view if o.kind == "offer" and o.t == who]
        if not of: return None
        t = g.choice(of)
    return Op(who, dev, k, t, v, heads)
def rnd(seed, n):
    g = random.Random(seed); acc = list("OABCD"); ops, h = base("A", "B", admins="A" if g.random() < .7 else ""); ops = set(ops); extra = 0
    if g.random() < .6: ops.add(Op("O", 1, "open", v=True, parents=[h]))
    while extra < n:
        tips = g.sample(sorted(ops, key=lambda o: o.id), min(len(ops), g.choice([1, 1, 2, 3]))) if g.random() < .6 else list(ops)
        view = frozenset().union(*[o.anc | {o} for o in tips]); who, dev = g.choice(acc), g.choice([1, 2]); o = rnd_op(g, acc, view, who, dev)
        if o is None: continue
        L = Log(view | {o}); L.walk()
        if o.kind not in ("devices", "accept") and g.random() < .93:
            if o.kind == "offer" and not L.as_owner(o): continue
            if o.kind != "offer" and (o not in L.st or L.state()[1] == Log(view).state()[1] and o.kind not in ("open", "send")): continue
        ops.add(o); extra += 1
    seen = [o for o in ops if o.kind == "accept"]; g.shuffle(seen)       # an app gets parents first
    out = []
    while seen: a = next(x for x in seen if not any(y in x.anc for y in seen)); seen.remove(a); out.append(a)
    return ops, out
def props(runs, first=0, n=9, many=11):
    bad = {}; stat = dict(one=0, late=0, void=0, out_late=0, reigns=0)
    def hit(k, s): bad.setdefault(k, []).append(s)
    for s in range(first, first + runs):
        ops, seen = rnd(s, n); L = Log(ops, seen); now = L.state(); g = random.Random(s); lv = L.lv; people = dict(now[1])
        stat["reigns"] += len(L.reigns) > 1
        if sum(1 for o in ops if o.kind not in FREE) <= many:
            sol = L.solutions(); stat["one"] += 1
            if len(sol) != 1 or sol[0] != L.st: hit(f"{len(sol)} solutions, or another one than the walk's", s)
        if people.get(now[0], (0,))[0] != OWNER or sum(v[0] == OWNER for v in people.values()) != 1: hit("not one owner who is in", s)
        for o in L.st:                                                    # nobody acts against somebody of their own level
            if o.kind in ("remove", "mute", "role") and o.v != ADMIN and lv(o) == 2 and L.person(o.t, L.st & o.anc, L.reign[o], lv)[0] >= ADMIN: hit("an admin acted against an admin", s)
        for o in ops:                                                     # something void changes nothing
            if o not in L.st and not any(o in q.anc for q in ops):
                stat["void"] += 1
                if Log(ops - {o}, [a for a in seen if a is not o]).state() != now: hit("something void changed the state", s)
        for _ in range(3):                                                # another order of arrival: another state only with other owners
            o2 = [o for o in seen]; g.shuffle(o2); q = []
            while o2: a = next(x for x in o2 if not any(y in x.anc for y in o2)); o2.remove(a); q.append(a)
            M = Log(ops, q); stat["order"] = stat.get("order", 0) + 1
            if M.reigns == L.reigns and M.state() != now: hit("the same owners, and another state", s)
        # late operations: by whom the present owner has removed, with parents that haven't seen it
        for r in [r for r in L.st if r.kind == "remove" and lv(r) == 1 and L.reign[r] == len(L.reigns) - 1 and r.t not in people
                  and not any(r in o.anc and r.t in (o.by, o.t) for o in ops)]:   # and that was the last word on them
            for _ in range(12):
                tips = [o for o in ops if r not in o.anc and o is not r]; tips = g.sample(sorted(tips, key=lambda o: o.id), min(len(tips), g.choice([1, 2])))
                view = frozenset().union(*[o.anc | {o} for o in tips]); more = set(); who = r.t
                for _ in range(g.choice([1, 1, 2, 3])):                   # alone, or by way of a helper
                    o = rnd_op(g, list("OABCDZ"), view, who, g.choice([1, 2]), g.choice(KINDS + ["leave", "devices", "devices"]))
                    if o is None or (o.kind == "accept" and L.reigns[-1][0] == o.t.by): continue      # an open offer of the present owner's: see the text
                    more.add(o); view = view | {o}
                    if o.kind == "add": who = o.t if o.t == "Z" else who
                if not more: continue
                stat["out_late"] += 1
                if Log(ops | more, seen + sorted((a for a in more if a.kind == "accept"), key=lambda a: a.id)).state() != now: hit("somebody whom the owner removed changed something afterwards", s)
        # an owner of before
        for w in {x[1] for x in L.reigns[1:]} - {now[0]}:
            for _ in range(8):
                tips = [o for o in ops if not L.sees(o, len(L.reigns) - 1)]
                if not tips: continue
                o0 = g.choice(sorted(tips, key=lambda o: o.id)); view = o0.anc | {o0}; o = Op(w, g.choice([1, 2]), "offer", g.choice([a for a in "ABCD" if a != w]), parents=[o0]); a = Op(o.t, 1, "accept", o, parents=[o]); d = Op(w, 2, "devices", v=1, parents=[o0]); stat["late"] += 1
                if Log(ops | {o, a, d}, seen + [a]).state()[0] != now[0]: hit("an owner of before took the group back", s)
    print(f"seeds {first} to {first + runs - 1}, {stat}"); print("  FOUND:" if bad else "  nothing found", {k: (len(v), v[:3]) for k, v in bad.items()})
if __name__ == "__main__":
    ok = cases() if len(sys.argv) < 3 else True
    if len(sys.argv) > 1: props(int(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 0)
