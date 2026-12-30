"""Whose key counts for an operation, ninth draft (docs/spec/M5b-layouts.md 4.3), on top of the rules of reigns.py.
   python key_lists.py              the cases
   python key_lists.py N [first]    and N random histories, with honest keys and with a cheat's
   python key_lists.py loops N [first]    N small ones in which members add people who leave and become admins
An operation carries the key it is signed with, by name: 'X1' is the true key of X's device 1, 'X1~' one of a cheat's. Promotions and offers list
the target's keys, `Devices` the own ones. The owner can list them again when taking the role away. A session tells the true key, always. A manifest is only the set of devices that it names. Not in it: cryptography, time."""
import random, sys
import reigns as R
from reigns import ADMIN, MEMBER, OUT, OWNER, beside
LOOP = True                                                              # False: a member's Add gives a key at level 2, too, as the ninth draft had it (found by the log's helper)
ORCH = False                                                             # True: a reign's keys from all its starts, as in issue #1, 8205264498
def op(by, dev, kind, t=None, v=None, parents=(), k=None, names=None, join=None):
    o = R.Op(by, dev, kind, t, v, parents); o.k = k or f"{by}{dev}"; o.join = join
    if names is None and kind in ("role", "offer") and v != MEMBER: names = {1: f"{t}1", 2: f"{t}2"}
    o.names = names or {}; return o
class Log(R.Log):
    """arr: all operations in the order in which they came. said: the devices that this app has a session with, as (account, device).
    man: the devices in each account's manifest, 1 and 2 if it isn't in it"""
    def __init__(s, ops, arr=None, said=(), cap=250, man=None):
        s.ops = sorted(ops, key=lambda o: o.id); s.cap = cap; s.cache = {}; s.memo = {}; s.man = man or {}
        s.arr = [o for o in (arr or s.ops) if o in ops]; s.said = {}
        for a, d in said: s.said.setdefault(a, {})[d] = {f"{a}{d}"}
        s.devs = {}
        for o in s.arr:
            if o.kind == "devices": s.devs.setdefault(o.by, []).append(o)
        first = next(o for o in s.ops if o.kind == "create"); s.first = first.by
        s.reigns = [(first.by, None)]; s.starts = [None]; s.rkeys = [{first.dev: {first.k}}]; acc = [o for o in s.arr if o.kind == "accept" and o.t.kind == "offer" and o.t in o.anc and o.t.t == o.by]
        def good(o, base):                                               # its key is known, and it hadn't seen its device revoked
            return o.k in s.closure(o.by, base, o.anc).get(o.dev, ()) and not any(e.v == o.dev and e in o.anc for e in s.against(o.by, base))
        while True:
            i = len(s.reigns) - 1; now = s.reigns[-1][0]
            of = [a for a in acc if a.t.by == now and s.sees(a.t, i) and good(a.t, s.rkeys[i]) and good(a, s.lists([a.t]))]
            if not of: break
            keys = s.lists([of[0].t])                                    # the first that came says who, and whose keys
            nxt = {a for a in of if a.by == of[0].by and (ORCH or good(a, keys))}
            if ORCH: keys = s.lists([a.t for a in nxt])
            if nxt and now == of[0].by: nxt = {a for a in nxt if a.t is of[0].t}
            s.reigns.append((of[0].by, now)); s.starts.append(nxt); s.rkeys.append(keys)
        for i in range(len(s.reigns) - 2, 0, -1): s.starts[i] = {x for x in s.starts[i] if any(x in a.t.anc for a in s.starts[i + 1])}      # from the last reign to the first: what the end hasn't seen is no start any more
        s.ends = [{a.t for a in st} if st else set() for st in s.starts[1:]] + [set()]
        s.reign = {o: max(i for i in range(len(s.reigns)) if s.sees(o, i)) for o in s.ops}
        s.by_t = {}
        for o in s.ops:
            if o.kind in ("add", "remove", "mute", "unmute", "role"): s.by_t.setdefault(o.t, []).append(o)
            if o.kind == "leave": s.by_t.setdefault(o.by, []).append(o)
        s.level = {}
    @staticmethod
    def lists(ps):
        b = {}
        for p in ps:
            for d, key in p.names.items(): b.setdefault(d, set()).add(key)
        return b
    def closure(s, x, base, view):
        h = (x, frozenset((d, frozenset(v)) for d, v in base.items()), view)
        if h in s.memo: return s.memo[h]
        said = s.said.get(x, {}); names = {d: v for d, v in base.items() if d is not None}; man = s.man.get(x, (1, 2)); eff = []
        if None in base and any(d in said and v != said[d] for d, v in names.items()): names = {}                     # a session said otherwise
        t = {d: set(v) for d, v in names.items() if d in man}; t.update({d: v for d, v in said.items() if d in man})
        for d in s.devs.get(x, ()):
            if d not in view or d.k not in s.closure(x, base, d.anc).get(d.dev, ()): continue                       # its key counts by what it has seen
            if not any(e.v == d.dev and e in d.anc for e in eff):
                for dev, key in d.names.items():
                    if dev in man: t.setdefault(dev, {key})                                                          # the first key named for a device counts
            eff.append(d)
        s.memo[h] = t; return t
    def against(s, x, base):
        """x's Devices that count beside or against an operation with this list, each by what it has seen itself"""
        return [d for d in s.devs.get(x, ()) if d.k in s.closure(x, base, d.anc).get(d.dev, ())]
    def gone(s, x, V, k, lv):
        """x's last times out, seen again by a standing Add: what was before them counts no longer"""
        adds = [a for a in s.by_t.get(x, ()) if a.kind == "add" and a in V and not (s.low and lv(a) == 3)]
        if not adds: return [], adds
        outs = [e for e in s.about(x, V, k, lv)[1] if e.kind in ("remove", "leave") and any(e in a.anc for a in adds)]
        return outs, adds
    def base_of(s, o, st, lv):
        """the list that counts for o: of the reign; the last one of x that o has seen; or the first Devices that came with a join key"""
        r = s.reign[o]; x = o.by
        if s.reigns[r][0] == x: return s.rkeys[r]
        V = st & o.anc; outs, adds = s.gone(x, V, r, lv); before = lambda p: any(p in e.anc for e in outs)
        j = max((i for i in range(r + 1) if x in s.reigns[i]), default=None)
        pro = [p for p in s.by_t.get(x, ()) if p.kind == "role" and p.names and p in V and (j is None or s.sees(p, j)) and not before(p)]
        pro = [p for p in pro if not any(p in q.anc for q in pro)]; own = [p for p in pro if lv(p) == 1]
        if pro: return s.lists(own or pro)
        i = max((i for i in range(r + 1) if s.reigns[i][0] == x), default=None)
        if i is not None and not outs: return s.rkeys[i]
        if x == s.first and not outs: return {}
        adds = [a for a in adds if not before(a) and (not outs or any(e in a.anc for e in outs))]
        d = next((d for d in s.devs.get(x, ()) if d.join in adds and d.join in d.anc and s.shows(d)), None)      # o needn't have seen it
        return {**({} if d is None else {e: {key} for e, key in d.names.items()}), None: {None}}
    def shows(s, d):
        """a join key signs one Devices, the first that came"""
        return next(q for q in s.devs[d.by] if q.join is d.join and d.join in q.anc) is d
    # while levels 1 and 2 are settled an Add of level 3 gives nobody a key, or a level would need a later one. The walk does it by its order
    low = False
    def mode(s, low, f):
        old, s.low = s.low, low
        try: return f()
        finally: s.low = old
    def lv_of(s, st):
        memo = {}
        def lv(o):
            if o not in memo:
                who = lambda: s.people(st & o.anc, s.reign[o], lv).get(o.by, (OUT,))[0]
                memo[o] = 1 if s.as_owner(o) else 2 if s.mode(LOOP, who) == ADMIN else 3 if s.mode(False, who) == MEMBER else None
            return memo[o]
        return lv
    def known(s, o, st, lv): return o.k in s.closure(o.by, s.base_of(o, st, lv), o.anc).get(o.dev, ())
    def about(s, x, st, k, lv):
        start, ops = super().about(x, st, k, lv)
        ops = [o for o in ops if o.kind != "leave" or s.known(o, st, lv)]; pro = [o for o in ops if o.kind == "role" and o.names]
        return start, [o for o in ops if o.kind != "leave" or all(o.k in s.closure(x, s.lists([p]), o.anc).get(o.dev, ()) for p in pro if beside(p, o))]
    def stands(s, o, st, lv):
        if o.kind in R.FREE: return True
        L = lv(o); return L is not None and s.mode(LOOP and L < 3, lambda: s.stands_(o, st, lv, L))
    def stands_(s, o, st, lv, L):
        base = s.base_of(o, st, lv)
        if o.k not in s.closure(o.by, base, o.anc).get(o.dev, ()): return False
        s.dev = s.against(o.by, base)                                     # Devices of the same account: by the list that counts for o, each by what it has seen
        if L > 1:
            for p in s.by_t.get(o.by, ()):                               # the owner has said since whose keys they are
                if p.kind == "role" and p.names and p in st and lv(p) == 1 and beside(p, o) and o.k not in s.closure(o.by, s.lists([p]), o.anc).get(o.dev, ()): return False
            for i, (new, _) in enumerate(s.reigns):
                if i and new == o.by and not s.sees(o, i) and not any(o in a.anc for a in s.starts[i]) and o.k not in s.closure(new, s.rkeys[i], o.anc).get(o.dev, ()): return False
        keep = s.by_t.get(o.by); s.by_t[o.by] = [q for q in keep or () if q.kind != "leave" or q.k in s.closure(o.by, base, q.anc).get(q.dev, ())]
        try: return super().stands(o, st, lv)
        finally:
            if keep is None: del s.by_t[o.by]
            else: s.by_t[o.by] = keep
    def keys(s):
        """what goes into S: the keys that count today, for each account that is in"""
        st, lv = s.walk(), s.lv; k = len(s.reigns) - 1; end = [o for o in s.ops if not any(o in q.anc for q in s.ops)]; out = {}
        for x in dict(s.state(st, lv)[1]):
            e = R.Op(x, 0, "end", parents=end); s.reign[e] = k; out[x] = {d: frozenset(v) for d, v in s.closure(x, s.base_of(e, st, lv), e.anc).items()}
        return out
# ---------------------------------------------------------------- cases
def start(*who, admins=(), joined=True):
    h = op("O", 1, "create"); ops = {h}; n = op("O", 1, "devices", parents=[h], names={1: "O1", 2: "O2"}); ops.add(n); h = n; j = {}
    for w in who: h = j[w] = op("O", 1, "add", w, parents=[h]); ops.add(h)
    if joined:
        for w in who: ops.add(op(w, 1, "devices", parents=[j[w]], join=j[w], names={1: w + "1", 2: w + "2"}))
    for a in admins: h = op("O", 1, "role", a, ADMIN, [h]); ops.add(h)
    return ops, h, j
def fake(x, dev, kind, *a, **k): return op(x, dev, kind, *a, k=f"{x}{dev}~", **k)
def cases():
    res = []
    def T(name, ops, want, arr=None, said=(), many=True, man=None):
        L = Log(ops, arr, said, man=man); r = {x: {OWNER: "owner", ADMIN: "admin", MEMBER: "member"}[v[0]] + ("/muted" if v[1] else "") for x, v in L.state()[1]}; n = len(L.solutions()) if many else 1
        ok = n == 1 and want(r, L); res.append(ok); print(f"{'ok  ' if ok else 'BAD '} {name:104}{'' if ok else '%s, %d solutions' % (r, n)}")
    lie = lambda x, j, **k: op(x, 1, "devices", parents=[j], join=j, k=x + "1~", names={1: x + "1~", 2: x + "2~"}, **k)
    # the adder is first: a made-up Devices goes along with the Add, the true one comes second
    def newcomer(admins=""):
        ops, h, j = start("A", "M", admins="A"); a = op("A", 1, "add", "V", parents=[h]); f = lie("V", a); d = op("V", 1, "devices", parents=[a], join=a, names={1: "V1", 2: "V2"}); return ops | {a, f, d}, a, [*sorted(ops, key=lambda o: o.id), a, f, d]
    ops, a, arr = newcomer(); p = op("O", 1, "role", "V", ADMIN, [a]); x = fake("V", 1, "remove", "M", parents=[p]); y = op("V", 1, "remove", "M", parents=[p])
    T("the adder has signed for the newcomer, who becomes an admin: the made-up key can do nothing", ops | {p, x}, lambda r, L: "M" in r, arr + [p, x])
    T("... and the true one can", ops | {p, y}, lambda r, L: "M" not in r, arr + [p, y])
    l = fake("V", 1, "leave", parents=[next(o for o in ops if o.k == "V1~")]); T("... a Leave with the made-up key, dated back to before the promotion, does nothing", ops | {p, l}, lambda r, L: r.get("V") == "admin", arr + [p, l])
    l2 = fake("V", 1, "leave", parents=[p]); T("... nor after it", ops | {p, l2}, lambda r, L: r.get("V") == "admin", arr + [p, l2])
    dv = fake("V", 2, "devices", v=1, parents=[a]); T("... nor a made-up Devices that revokes the true phone", ops | {p, y, dv}, lambda r, L: "M" not in r, arr + [p, dv, y])
    T("... and a plain newcomer's made-up Leave works until there's a session (what a lying adder has left)", ops | {l}, lambda r, L: "V" not in r, arr + [l]); T("... which ends it", ops | {l}, lambda r, L: r.get("V") == "member", arr + [l], said=[("V", 1)])
    t = op("O", 1, "offer", "V", parents=[a]); ac = fake("V", 1, "accept", t, parents=[t]); at = op("V", 1, "accept", t, parents=[t])
    T("the group is offered to the newcomer: the made-up key can't accept", ops | {t, ac}, lambda r, L: r["O"] == "owner", arr + [t, ac]); T("... also if that comes first", ops | {t, ac, at}, lambda r, L: r["V"] == "owner" and L.starts[1] == {at}, arr + [t, ac, at])
    z = fake("V", 1, "remove", "A", parents=[at]); T("... nor act as the owner afterwards", ops | {t, at, z}, lambda r, L: r["A"] == "admin", arr + [t, at, z])
    # years later
    ops, h, j = start("A", "D", "M"); t = op("O", 1, "offer", "D", parents=[h]); a = op("D", 1, "accept", t, parents=[t]); again = lie("D", j["D"]); x = fake("D", 1, "remove", "M", parents=[a]); arr = [*sorted(ops, key=lambda o: o.id), t, a, again, x]
    T("whoever added today's owner signs a second Devices with the old join key", ops | {t, a, again, x}, lambda r, L: "M" in r, arr)
    ops2, h2, _ = start("A", "D", "M"); h3 = op("O", 1, "open", v=True, parents=[h2]); again = op("D", 3, "devices", parents=[j2 := next(o for o in ops2 if o.kind == "add" and o.t == "D")], join=j2, k="D3~", names={3: "D3~"}); x2 = op("D", 3, "add", "Z", parents=[h3, again], k="D3~")
    T("... and with it speaks for somebody who is still a plain member: not then either", ops2 | {h3, again, x2}, lambda r, L: "Z" not in r)
    # found here: an owner of before names keys of their own in a second offer to the same account
    start_ops, start_h = ops, h
    t2 = op("O", 2, "offer", "D", parents=[h], names={1: "D1~", 2: "D2~"}); a2 = fake("D", 1, "accept", t2, parents=[t2]); x = fake("D", 1, "remove", "M", parents=[a2])
    T("O gave the group to D. Later O offers it to 'D' again, dated back, with keys of O's own, and accepts as D", ops | {t, a, t2, a2, x}, lambda r, L: "M" in r and r["D"] == "owner", [*sorted(ops, key=lambda o: o.id), t, a, t2, a2, x])
    T("... where that came first, the two apps have different keys for D, and S shows it", ops | {t, a, t2, a2}, lambda r, L: L.keys() != Log(ops | {t, a, t2, a2}).keys(), [*sorted(ops, key=lambda o: o.id), t2, a2, t, a])
    T("... until a session says whose they are", ops | {t, a, t2, a2, x}, lambda r, L: "M" in r and L.keys()["D"] == Log(ops | {t, a, t2, a2}).keys()["D"], [*sorted(ops, key=lambda o: o.id), t2, a2, x, t, a], said=[("D", 1), ("D", 2)])
    # orch: a copy of an operation, signed with another key and sent ahead of the real one. By the hash it's another operation (layouts 4.1)
    ops, h, j = start("A", "M", admins="A"); real = op("O", 1, "remove", "M", parents=[h]); copy = op("O", 1, "remove", "M", parents=[h], k="M1~")
    T("H11 the owner removes M, who sends the same fields with a key of their own ahead", ops | {copy, real}, lambda r, L: "M" not in r, [*sorted(ops, key=lambda o: o.id), copy, real])
    T("... with the copy alone, as where the real one was 'here already', M stays", ops | {copy}, lambda r, L: "M" in r)
    # the group changes hands again and again
    ops, h, j = start("D", "E", "M"); g = set(ops); tip, own, first = h, "O", None
    for to in "DEODEO":
        t = op(own, 1, "offer", to, parents=[tip]); tip = op(to, 1, "accept", t, parents=[t]); own = to; g |= {t, tip}; first = first or tip
    t2 = op("O", 2, "offer", "D", parents=[h], names={1: "D1~", 2: "D2~"}); a2 = fake("D", 1, "accept", t2, parents=[t2]); x = fake("D", 1, "remove", "M", parents=[a2]); arr = [*sorted(g, key=lambda o: o.id), t2, a2, x]
    T("changed hands six times: the last one is the owner", g, lambda r, L: r["O"] == "owner" and len(L.reigns) == 7); T("... and the second offer with false keys, dated back, does nothing", g | {t2, a2, x}, lambda r, L: r["O"] == "owner" and "M" in r, arr)
    # orch and the reference, 8218446351
    t2 = op("O", 2, "offer", "D", parents=[start_h], names={3: "D3~"}); a2 = op("D", 3, "accept", t2, parents=[t2], k="D3~"); x = op("D", 3, "remove", "M", parents=[a2], k="D3~")
    T("a list names a device that D doesn't have, and comes first: it counts for nothing", start_ops | {t2, a2, x}, lambda r, L: r["O"] == "owner" and "M" in r)
    ops, h, j = start("A", "X", "M", admins="A"); f = op("A", 1, "role", "X", ADMIN, [h], names={1: "X1~"}); rx = op("O", 1, "remove", "X", parents=[f]); ax = op("O", 1, "add", "X", parents=[rx]); dx = op("X", 1, "devices", parents=[ax], join=ax, names={1: "X1", 2: "X2"}); p = op("O", 1, "open", v=True, parents=[dx]); y = op("X", 1, "add", "Z", parents=[p]); z = fake("X", 1, "add", "Y", parents=[p])
    T("an admin's false list for X ends once X was out and is added again", ops | {f, rx, ax, dx, p, y, z}, lambda r, L: "Z" in r and "Y" not in r)
    pl = op("O", 1, "open", v=True, parents=[h]); again = op("M", 1, "add", "A", parents=[pl]); ja = lie("A", again); z = fake("A", 1, "remove", "X", parents=[ja]); T("a member adds an admin once more and signs for them: nothing", ops | {pl, again, ja, z}, lambda r, L: "X" in r)
    dm = op("O", 1, "role", "X", MEMBER, [f], names={1: "X1", 2: "X2"}); p = op("O", 1, "open", v=True, parents=[dm]); y = op("X", 1, "add", "Z", parents=[p, *(o for o in ops if o.by == "X")]); z = fake("X", 1, "add", "Y", parents=[p]); T("... or with the owner's list, when they take the role away", ops | {f, dm, p, y, z}, lambda r, L: "Z" in r and "Y" not in r)
    ops, h, j = start("A", "M", admins="A"); a = op("A", 1, "add", "V", parents=[h]); fv = op("V", 1, "devices", parents=[a], join=a, k="V1~", names={1: "V1~"}); p = op("O", 1, "open", v=True, parents=[fv]); y = op("V", 2, "add", "Z", parents=[p])
    T("the adder's list leaves out a device: with a session what it says counts", ops | {a, fv, p, y}, lambda r, L: "Z" in r, said=[("V", 2)])
    # found here: the thief's act hasn't seen the device that revokes the stolen phone
    ops, h, j = start("V", "M"); p = op("O", 1, "role", "V", ADMIN, [h], names={1: "V1"}); n3 = op("V", 1, "devices", parents=[p], names={3: "V3"}); rv = op("V", 3, "devices", v=1, parents=[n3]); x = op("V", 1, "remove", "M", parents=[p])
    T("a phone linked later revokes the stolen one, whose acts are dated back to before that", ops | {p, n3, rv, x}, lambda r, L: "M" in r, man={"V": (1, 2, 3)})
    ops, h, j = start("M"); a = op("O", 1, "add", "V", parents=[h]); fv = op("V", 1, "devices", parents=[a], join=a, names={1: "V1", 2: "V2"}); o1 = op("O", 1, "open", v=True, parents=[h]); n3 = op("V", 1, "devices", parents=[fv], names={3: "V3"}); rv = op("V", 3, "devices", v=2, parents=[n3]); x = op("V", 2, "add", "Z", parents=[a, o1])
    T("the thief's act hasn't even seen the account's first Devices, and there's a session with the phone", ops | {a, fv, o1, n3, rv, x}, lambda r, L: "Z" not in r, said=[("V", 2)], man={"V": (1, 2, 3)})
    # found by the log's helper: a Leave whose key hangs on a member's Add
    def half(m, x, h, victim):
        a = op(m, 1, "add", x, parents=[h]); d = op(x, 1, "devices", parents=[a], join=a, names={1: x + "1", 2: x + "2"}); l = op(x, 1, "leave", parents=[d]); p = op("O", 1, "role", x, ADMIN, [d]); return {a, d, l, p, op(x, 1, "remove", victim, parents=[l, p])}
    ops, h, j = start("M", "N"); o = op("O", 1, "open", v=True, parents=[h, *(q for q in ops if q.kind == "devices")])
    T("two people whom members added leave, are promoted beside that, and remove each other's adder", ops | {o} | half("M", "B", o, "N") | half("N", "C", o, "M"), lambda r, L: not {"M", "N"} & set(r))
    # an admin names keys of their own for somebody else
    ops, h, j = start("B", "X", "M", admins="B"); f = op("B", 1, "role", "X", ADMIN, [h], names={1: "X1~"}); p = op("O", 1, "role", "X", ADMIN, [h]); x = fake("X", 1, "remove", "M", parents=[f]); arr = [*sorted(ops, key=lambda o: o.id)]
    T("an admin promotes X with a key of their own and acts as X (they could have added somebody)", ops | {f, x}, lambda r, L: "M" not in r, arr + [f, x])
    T("... the owner promotes X beside it: over", ops | {f, x, p}, lambda r, L: "M" in r and r["X"] == "admin", arr + [f, x, p])
    p2 = op("O", 1, "role", "X", ADMIN, [f]); y = op("X", 1, "mute", "M", parents=[p2]); T("... or after it", ops | {f, x, p2, y}, lambda r, L: r.get("M") == "member/muted", arr + [f, x, p2, y])
    T("... or removes the admin", ops | {f, x, op("O", 1, "remove", "B", parents=[h])}, lambda r, L: r.get("X") == "member" and "M" in r)
    q = op("O", 1, "role", "X", ADMIN, [h]); f = op("B", 1, "role", "X", ADMIN, [h], names={1: "X1~", 2: "X2~"}); x = fake("X", 1, "remove", "M", parents=[q, f]); T("the owner's list and an admin's beside each other: the owner's", ops | {q, f, x}, lambda r, L: "M" in r)
    # devices
    ops, h, j = start("V", "M"); r1 = op("V", 2, "devices", v=1, parents=[h]); p = op("O", 1, "role", "V", ADMIN, [r1], names={2: "V2"}); nn = op("V", 1, "devices", parents=[r1], names={3: "V3~"}); x = op("V", 3, "remove", "M", parents=[p, nn], k="V3~")
    T("a stolen phone that knows of its revocation names a key for a new device", ops | {r1, p, nn, x}, lambda r, L: "M" in r)
    nn = op("V", 1, "devices", parents=[h], names={2: "V2~"}); p = op("O", 1, "role", "V", ADMIN, [h]); x = fake("V", 2, "remove", "M", parents=[p]); T("a stolen phone names another key for the other device: the first counts", ops | {nn, p, x}, lambda r, L: "M" in r)
    ops, h, j = start("V", "M"); own = [h, *(o for o in ops if o.by == "V")]; n3 = op("V", 1, "devices", parents=own, names={3: "V3"}); p = op("O", 1, "role", "V", ADMIN, own, names={1: "V1"}); x = op("V", 3, "remove", "M", parents=[p, n3]); y = op("V", 2, "remove", "M", parents=[p])
    T("the giver knew one device only: the others follow from it", ops | {n3, p, x}, lambda r, L: "M" not in r, man={"V": (1, 2, 3)}); T("... also one that only the first Devices lists", ops | {p, y}, lambda r, L: "M" not in r)
    # the first owner, and one operation that nobody can settle
    ops, h, j = start("A", "M", admins="A"); s = op("A", 1, "add", "O", parents=[h]); x = lie("O", s); y = fake("O", 1, "remove", "M", parents=[x]); rm = op("O", 1, "remove", "A", parents=[h]); T("an admin adds the first owner once more and signs for them", ops | {s, x, y, rm}, lambda r, L: r["O"] == "owner" and "M" in r and "A" not in r)
    ops, h, j = start("V", "M"); d1 = op("V", 1, "devices", parents=[h], names={3: "V3"}); p = op("O", 1, "role", "V", ADMIN, [h], names={1: "V1"}); d2 = op("V", 3, "devices", v=1, parents=[d1]); d3 = op("V", 1, "devices", parents=[d2], names={4: "V4"}); T("the key of a Devices follows from one that came before it, never from a later one", ops | {d1, p, d2, d3}, lambda r, L: 4 not in L.keys()["V"] and 3 in L.keys()["V"], man={"V": (1, 2, 3, 4)})
    print(f"{sum(res)} of {len(res)} cases as they should be"); return all(res)
# ---------------------------------------------------------------- random
def dress(g, ops, seen):
    """an honest history of reigns.py gets its keys: who is added shows its devices at once, and whoever has seen the Add has seen that. Promotions
    and offers list the target's devices. Returns the operations and an order of arrival"""
    one = {a: g.choice([1, 2]) for a in "ABCD"} | {"O": 1}; new = {}; out = set()      # who shows the devices; at times a giver knows that one only
    for o in sorted(ops, key=lambda o: o.id):
        ps = [new[p] for p in o.parents]; t = new[o.t] if isinstance(o.t, R.Op) else o.t; names = {}
        if o.kind == "accept": t = next(q for q in out if q.old is o.t)
        if o.kind == "offer" or (o.kind == "role" and (o.v == ADMIN or g.random() < .5)):
            names = {d: f"{t}{d}" for d in (g.choice([(1, 2), (one[t],)]) if any(a.kind == "add" and a.t == t for a in set(ps).union(*[p.anc for p in ps])) else (1, 2))}
        n = new[o] = op(o.by, o.dev, o.kind, t, o.v, ps, names=names); n.old = o; out.add(n)
        if o.kind == "create" or (o.kind == "add" and o.t != "O"):
            x = "O" if o.kind == "create" else o.t; d = op(x, one[x], "devices", parents=[n], join=n if o.kind == "add" else None, names={1: x + "1", 2: x + "2"}); d.old = None; out.add(d); new[o] = d
    return out, arrival(g, out, [next(q for q in out if q.old is a) for a in seen])
def arrival(g, ops, seen=None, first=()):
    """parents first; the accepts in the order `seen`; the Devices of an Add or Create at once, as it comes in the same bundle"""
    left = set(ops) - set(first); out = list(first); here = set(first); acc = [a for a in (seen or []) if a in left]
    while left:
        can = sorted((o for o in left if all(p in here for p in o.parents)), key=lambda o: o.id)
        now = [o for o in can if o.kind == "devices" and (o.join or o.names)] or [o for o in can if o.kind != "accept" or not acc or o is acc[0]] or can
        o = g.choice(now); left.discard(o); out.append(o); here.add(o)
        if o in acc: acc.remove(o)
    return out
def props(runs, first=0, n=8, many=10):
    bad = {}; stat = dict(skipped=0, same=0, unheard=0, stolen=0, one=0, forged=0, healed=0)
    def hit(k, s): bad.setdefault(k, []).append(s)
    everybody = [(a, d) for a in "OABCD" for d in (1, 2)]
    for s in range(first, first + runs):
        g = random.Random(s); plain, seen = R.rnd(s, n)
        if any(o.kind in ("leave", "devices") and o.by != "O" and not any(a.kind == "add" and a.t == o.by for a in o.anc) for o in plain): stat["skipped"] += 1; continue      # no honest device signs that before its account was added
        want = R.Log(plain, seen).state(); ops, arr = dress(g, plain, seen); said = [x for x in everybody if g.random() < .3]
        L = Log(ops, arr, said); now = L.state(); stat["same"] += 1
        if any(o.kind == "leave" and not L.known(o, L.st, L.lv) for o in ops): stat["unheard"] += now != want      # whoever leaves after an Add that doesn't count hasn't left
        elif now != want: hit("honest keys, and another state than without keys", s)
        # a phone is stolen at the end; the account's other one links a third, and that one revokes it. The thief dates back
        in_ = [x for x, v in now[1]]; h = random.Random(-1 - s)
        if in_:
            x = h.choice(in_); bad_ = h.choice([1, 2]); tip = [o for o in ops if not any(o in q.anc for q in ops)]
            if (x, bad_) in {(o.by, o.v) for o in ops if o.kind == "devices"} or (x, 3 - bad_) in {(o.by, o.v) for o in ops if o.kind == "devices"}: x = None
            if x:
                n3 = op(x, 3 - bad_, "devices", parents=tip, names={3: x + "3"}); rv = op(x, 3, "devices", v=bad_, parents=[n3]); th = set()
                for _ in range(h.choice([1, 2, 3])):
                    kd = h.choice(["remove", "add", "role", "mute", "open"]); t = h.choice([a for a in "OABCDE" if a != x]); v = h.choice([ADMIN, MEMBER]) if kd == "role" else h.random() < .5 if kd == "open" else None
                    th.add(op(x, bad_, kd, None if kd == "open" else t, v, h.sample(sorted(ops | th, key=lambda o: o.id), h.choice([1, 2])), names={1: t + "1", 2: t + "2"} if v == ADMIN and kd == "role" else {}))
                o3 = ops | {n3, rv}; m3 = {x: (1, 2, 3)}; before = Log(o3, arr + [n3, rv], said, man=m3).state(); stat["stolen"] += 1
                if Log(o3 | th, arrival(h, o3 | th, None, arr + [n3, rv]), said, man=m3).state() != before: hit("a thief's acts dated back count", s)
        # a cheat C signs in the name of others, with keys and lists of their own, dated back or not. Everybody honest has been heard of before
        who = dict(now[1]); liars = [x for x in "ABCD" if who.get(x, (0,))[0] <= MEMBER and x != now[0]]
        if not liars or now[2]: continue                                  # somebody who has no right to anything today
        me = g.choice(liars); more = set(); tips = sorted(ops, key=lambda o: o.id)
        for _ in range(g.choice([1, 2, 3, 4])):
            x = g.choice([a for a in "OABCD" if a != me]); dev = g.choice([1, 2]); kind = g.choice(["remove", "add", "role", "role", "mute", "open", "leave", "devices", "devices", "offer", "accept", "accept"])
            ps = g.sample(sorted(ops | more, key=lambda o: o.id), g.choice([1, 1, 2])); t = v = None; j = None; names = {}
            if kind in ("remove", "add", "role", "mute", "offer"): t = g.choice([a for a in "OABCD" if a != x])
            if kind == "role": v = g.choice([ADMIN, ADMIN, MEMBER])
            if kind == "open": v = g.random() < .5
            if kind in ("role", "offer") and v != MEMBER: names = {1: t + "1~", 2: t + "2~"}
            if kind == "devices":
                v = g.choice([None, 3 - dev]); names = {d: f"{x}{d}~" for d in (1, 2, 3)}; adds = [a for a in tips if a.kind == "add" and a.t == x]
                if adds and g.random() < .6: j = g.choice(adds); ps = [j]
            if kind == "accept":
                of = [o for o in sorted(ops | more, key=lambda o: o.id) if o.kind == "offer" and o.t == x]
                if not of: continue
                t = g.choice(of); ps = [t]
            more.add(op(x, dev, kind, t, v, ps, k=f"{x}{dev}~", names=names, join=j))
        # and what they can sign in their own name, with false lists: only what they had the right to
        if g.random() < .5:
            o = g.choice(tips); t = g.choice([a for a in "OABCD" if a != me]); k2 = g.choice(["offer", "role"]); f = op(me, 1, k2, t, ADMIN if k2 == "role" else None, [o], names={1: t + "1~", 2: t + "2~"})
            if Log(ops | {f}, arr + [f], said).state() == now:
                more.add(f); more.add(fake(t, 1, "accept" if k2 == "offer" else g.choice(["remove", "add", "mute"]), f if k2 == "offer" else g.choice([a for a in "OABCD" if a != t]), parents=[f]))
        if not more: continue
        stat["forged"] += 1; all_ = ops | more; M = Log(all_, arrival(g, all_, None, arr), said)
        if M.state() != now: hit("a cheat without rights changed something in the name of others", s)
        if sum(o.kind not in R.FREE for o in all_) <= many:
            sol = M.solutions(); stat["one"] += 1
            if len(sol) != 1 or sol[0] != M.st: hit(f"{len(sol)} solutions, or another one than the walk's", s)
        # with a session to everybody no order of arrival helps the cheat, but for who took a reign first
        a1 = arrival(g, all_, [a for a in arr if a.kind == "accept"]); H = Log(all_, a1, everybody); stat["healed"] += 1
        if H.reigns == Log(ops, [o for o in a1 if o in ops], everybody).reigns and H.state() != Log(ops, [o for o in a1 if o in ops], everybody).state(): hit("with sessions to everybody a false key still counts", s)
        if any(q.endswith("~") for v in H.keys().values() for d, ks in v.items() if d < 3 for q in ks): hit("with sessions to everybody a false key is still known", s)
    print(f"seeds {first} to {first + runs - 1}, {stat}"); print("  FOUND:" if bad else "  nothing found", {k: (len(v), v[:4]) for k, v in bad.items()})
def loops(runs, first=0):
    """members' Adds, promotions, Leaves and what these admins do: is there one state that agrees with itself, and is it the walk's?"""
    bad = {}; n_ = 0
    for s in range(first, first + runs):
        g = random.Random(s); ops, h, _ = start("M", "N"); o = op("O", 1, "open", v=True, parents=[h, *(q for q in ops if q.kind == "devices")]); ops.add(o); pool = [o]; joined = {}
        for _ in range(g.randint(5, 8)):
            k = g.choice(["join", "join", "leave", "role", "act", "act"]); pre = g.sample(pool, min(len(pool), g.choice([1, 1, 2]))); new = []
            if k == "join":
                m = g.choice("MNBC"); x = g.choice([p for p in "BCMN" if p != m]); a = op(m, 1, "add", x, parents=pre); d = op(x, 1, "devices", parents=[a], join=a, names={1: x + "1", 2: x + "2"}); joined.setdefault(x, []).append(d); new = [a, d]
            elif k == "role": new = [op("O", 1, "role", g.choice("BCMN"), ADMIN, pre)]
            elif k == "leave":
                x = g.choice("BC"); new = [op(x, 1, "leave", parents=[g.choice(joined[x])])] if x in joined else []
            else:
                x = g.choice("MNBC"); new = [op(x, 1, g.choice(["remove", "add", "remove"]), g.choice([p for p in "MNBC" if p != x]), parents=pre)]
            ops |= set(new); pool += new
        if sum(q.kind not in R.FREE for q in ops) > 11: continue
        L = Log(ops); w = L.walk(); sol = L.solutions(); n_ += 1
        if len(sol) != 1 or sol[0] != w: bad.setdefault(len(sol), []).append(s)
    print(f"loops, seeds {first} to {first + runs - 1}, {n_} tried;", "FOUND:" if bad else "nothing found", {k: (len(v), v[:3]) for k, v in bad.items()})
if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["loops"]: loops(*map(int, a[1:])); sys.exit()
    if len(a) < 2: cases()
    if a: props(int(a[0]), int(a[1]) if len(a) > 1 else 0)
