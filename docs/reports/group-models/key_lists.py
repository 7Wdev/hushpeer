"""Whose key counts for an operation, eighth draft (docs/spec/M5b-layouts.md 4.3), on top of the rules of reigns.py.
   python key_lists.py              the cases
   python key_lists.py N [first]    and N random histories, with honest keys and with a cheat's
An operation carries the key it is signed with, by name: 'X1' is the true key of X's device 1, 'X1~' one of a cheat's. Promotions and offers list
the target's keys, `Devices` the own ones. A session tells the true key, always. Not in it: cryptography, manifests, time."""
import random, sys
import reigns as R
from reigns import ADMIN, MEMBER, OWNER, beside
ORCH = False                                                             # True: a reign's keys from all its starts, as in issue #1, 8205264498
def op(by, dev, kind, t=None, v=None, parents=(), k=None, names=None, join=None):
    o = R.Op(by, dev, kind, t, v, parents); o.k = k or f"{by}{dev}"; o.join = join
    if names is None and kind in ("role", "offer") and v != MEMBER: names = {1: f"{t}1", 2: f"{t}2"}
    o.names = names or {}; return o
class Log(R.Log):
    """arr: all operations in the order in which they came. said: the devices that this app has a session with, as (account, device)"""
    def __init__(s, ops, arr=None, said=(), cap=250):
        s.ops = sorted(ops, key=lambda o: o.id); s.cap = cap; s.cache = {}; s.memo = {}
        s.arr = [o for o in (arr or s.ops) if o in ops]; s.said = {}
        for a, d in said: s.said.setdefault(a, {})[d] = {f"{a}{d}"}
        s.devs = {}
        for o in s.arr:
            if o.kind == "devices": s.devs.setdefault(o.by, []).append(o)
        first = next(o for o in s.ops if o.kind == "create"); s.first = first.by
        s.reigns = [(first.by, None)]; s.starts = [None]; s.rkeys = [{first.dev: {first.k}}]; acc = [o for o in s.arr if o.kind == "accept" and o.t.kind == "offer" and o.t in o.anc and o.t.t == o.by]
        def good(o, base):                                               # its key is known, and it hadn't seen its device revoked
            t, eff = s.closure(o.by, base); return o.k in t.get(o.dev, ()) and not any(e.v == o.dev and e in o.anc for e in eff)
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
    def closure(s, x, base):
        """the keys that follow from `base` (None: from the join key), and the Devices whose key is among them"""
        h = (x, None if base is None else frozenset((d, frozenset(v)) for d, v in base.items()))
        if h in s.memo: return s.memo[h]
        t = {d: set(v) for d, v in (base or {}).items()}; said = s.said.get(x, {}); eff = []; jd = None
        if base is None and x != s.first:
            jd = next((d for d in s.devs.get(x, ()) if d.join and d.join in d.anc and d.join.t == x), None)       # a join key signs one Devices, the first that came
            if jd and any(d in said and key not in said[d] for d, key in jd.names.items()): jd = None              # a session said otherwise
        t.update(said)
        for d in s.devs.get(x, ()):
            if d is jd or d.k in t.get(d.dev, ()):
                if not any(e.v == d.dev and e in d.anc for e in eff):
                    for dev, key in d.names.items(): t.setdefault(dev, {key})                                      # the first key named for a device counts
                eff.append(d)
        s.memo[h] = t, eff; return t, eff
    def base_of(s, o, st, lv):
        """the lists that count for o: of the reign, of the last promotions that o has seen, or none"""
        r = s.reign[o]; x = o.by
        if s.reigns[r][0] == x: return s.rkeys[r]
        j = max((i for i in range(r + 1) if x in s.reigns[i]), default=None)
        pro = [p for p in s.by_t.get(x, ()) if p.kind == "role" and p.v == ADMIN and p in st and p in o.anc and (j is None or s.sees(p, j))]
        pro = [p for p in pro if not any(p in q.anc for q in pro)]; own = [p for p in pro if lv(p) == 1]
        if pro: return s.lists(own or pro)
        i = max((i for i in range(r + 1) if s.reigns[i][0] == x), default=None)
        return None if i is None else s.rkeys[i]
    def known(s, o, st, lv): return o.k in s.closure(o.by, s.base_of(o, st, lv))[0].get(o.dev, ())
    def about(s, x, st, k, lv):
        start, ops = super().about(x, st, k, lv)
        ops = [o for o in ops if o.kind != "leave" or s.known(o, st, lv)]; pro = [o for o in ops if o.kind == "role" and o.v == ADMIN]
        return start, [o for o in ops if o.kind != "leave" or all(o.k in s.closure(x, s.lists([p]))[0].get(o.dev, ()) for p in pro if beside(p, o))]
    def stands(s, o, st, lv):
        if o.kind in R.FREE: return True
        L = lv(o)
        if L is None: return False
        t, s.dev = s.closure(o.by, s.base_of(o, st, lv))                 # Devices and Leaves of the same account are judged by the keys that count for o
        if o.k not in t.get(o.dev, ()): return False
        if L > 1:
            for p in s.by_t.get(o.by, ()):                               # the owner has said since whose keys they are
                if p.kind == "role" and p.v == ADMIN and p in st and lv(p) == 1 and beside(p, o) and o.k not in s.closure(o.by, s.lists([p]))[0].get(o.dev, ()): return False
            for i, (new, _) in enumerate(s.reigns):
                if i and new == o.by and not s.sees(o, i) and not any(o in a.anc for a in s.starts[i]) and o.k not in s.closure(new, s.rkeys[i])[0].get(o.dev, ()): return False
        keep = s.by_t.get(o.by); s.by_t[o.by] = [q for q in keep or () if q.kind != "leave" or q.k in t.get(q.dev, ())]
        try: return super().stands(o, st, lv)
        finally:
            if keep is None: del s.by_t[o.by]
            else: s.by_t[o.by] = keep
    def keys(s):
        """what goes into S: the keys that count today, for each account that is in"""
        st, lv = s.walk(), s.lv; k = len(s.reigns) - 1; end = R.Op("-", 0, "end", parents=[o for o in s.ops if not any(o in q.anc for q in s.ops)]); out = {}
        for x in dict(s.state(st, lv)[1]):
            e = R.Op(x, 0, "end", parents=end.parents); s.reign[e] = k; out[x] = {d: frozenset(v) for d, v in s.closure(x, s.base_of(e, st, lv))[0].items()}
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
    def T(name, ops, want, arr=None, said=(), many=True):
        L = Log(ops, arr, said); r = {x: {OWNER: "owner", ADMIN: "admin", MEMBER: "member"}[v[0]] + ("/muted" if v[1] else "") for x, v in L.state()[1]}; n = len(L.solutions()) if many else 1
        ok = n == 1 and want(r, L); res.append(ok); print(f"{'ok  ' if ok else 'BAD '} {name:104}{'' if ok else '%s, %d solutions' % (r, n)}")
    lie = lambda x, j, **k: op(x, 1, "devices", parents=[j], join=j, k=x + "1~", names={1: x + "1~", 2: x + "2~"}, **k)
    # the adder is first: a made-up Devices goes along with the Add, the true one comes second
    def newcomer(admins=""):
        ops, h, j = start("A", "M", admins="A"); a = op("A", 1, "add", "V", parents=[h]); f = lie("V", a); d = op("V", 1, "devices", parents=[a], join=a, names={1: "V1", 2: "V2"}); return ops | {a, f, d}, a, [*sorted(ops, key=lambda o: o.id), a, f, d]
    ops, a, arr = newcomer(); p = op("O", 1, "role", "V", ADMIN, [a]); x = fake("V", 1, "remove", "M", parents=[p]); y = op("V", 1, "remove", "M", parents=[p])
    T("the adder has signed for the newcomer, who becomes an admin: the made-up key can do nothing", ops | {p, x}, lambda r, L: "M" in r, arr + [p, x])
    T("... and the true one can", ops | {p, y}, lambda r, L: "M" not in r, arr + [p, y])
    l = fake("V", 1, "leave", parents=[a]); T("... a Leave with the made-up key, dated back to before the promotion, does nothing", ops | {p, l}, lambda r, L: r.get("V") == "admin", arr + [p, l])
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
    ops, h, j = start("V", "M"); n3 = op("V", 1, "devices", parents=[h], names={3: "V3"}); p = op("O", 1, "role", "V", ADMIN, [h], names={1: "V1"}); x = op("V", 3, "remove", "M", parents=[p, n3]); y = op("V", 2, "remove", "M", parents=[p])
    T("the giver knew one device only: the others follow from it", ops | {n3, p, x}, lambda r, L: "M" not in r); T("... also one that only the first Devices lists", ops | {p, y}, lambda r, L: "M" not in r)
    # the first owner, and one operation that nobody can settle
    ops, h, j = start("A", "M", admins="A"); s = op("A", 1, "add", "O", parents=[h]); x = lie("O", s); y = fake("O", 1, "remove", "M", parents=[x]); rm = op("O", 1, "remove", "A", parents=[h]); T("an admin adds the first owner once more and signs for them", ops | {s, x, y, rm}, lambda r, L: r["O"] == "owner" and "M" in r and "A" not in r)
    ops, h, j = start("V", "M"); d1 = op("V", 1, "devices", parents=[h], names={3: "V3"}); p = op("O", 1, "role", "V", ADMIN, [h], names={1: "V1"}); d2 = op("V", 3, "devices", v=1, parents=[d1]); d3 = op("V", 1, "devices", parents=[d2], names={4: "V4"}); T("the key of a Devices follows from one that came before it, never from a later one", ops | {d1, p, d2, d3}, lambda r, L: 4 not in L.keys()["V"] and 3 in L.keys()["V"])
    print(f"{sum(res)} of {len(res)} cases as they should be"); return all(res)
# ---------------------------------------------------------------- random
def dress(g, ops, seen):
    """an honest history of reigns.py gets its keys: who is added shows its devices, promotions and offers list them. Returns it with an order of arrival"""
    ops = set(ops); one = {a: g.choice([1, 2]) for a in "ABCD"} | {"O": 1}   # who shows the devices; at times a giver knows that one only
    for o in sorted(ops, key=lambda o: o.id):
        o.k = f"{o.by}{o.dev}"; o.join = None; o.names = {d: f"{o.t}{d}" for d in g.choice([(1, 2), (one[o.t],) if any(a.kind == "add" and a.t == o.t for a in o.anc) else (1, 2)])} if o.kind == "offer" or (o.kind == "role" and o.v == ADMIN) else {}
    for o in sorted(ops, key=lambda o: o.id):
        if o.kind == "create": ops.add(op("O", 1, "devices", parents=[o], names={1: "O1", 2: "O2"}))
        if o.kind == "add" and o.t != "O": ops.add(op(o.t, one[o.t], "devices", parents=[o], join=o, names={1: o.t + "1", 2: o.t + "2"}))
    return ops, arrival(g, ops, seen)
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
    bad = {}; stat = dict(skipped=0, same=0, one=0, forged=0, healed=0)
    def hit(k, s): bad.setdefault(k, []).append(s)
    everybody = [(a, d) for a in "OABCD" for d in (1, 2)]
    for s in range(first, first + runs):
        g = random.Random(s); plain, seen = R.rnd(s, n)
        if any(o.kind in ("leave", "devices") and o.by != "O" and not any(a.kind == "add" and a.t == o.by for a in o.anc) for o in plain): stat["skipped"] += 1; continue      # no honest device signs that before its account was added
        want = R.Log(plain, seen).state(); ops, arr = dress(g, plain, seen); said = [x for x in everybody if g.random() < .3]
        L = Log(ops, arr, said); now = L.state(); stat["same"] += 1
        if now != want: hit("honest keys, and another state than without keys", s)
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
if __name__ == "__main__":
    a = sys.argv[1:]
    if len(a) < 2: cases()
    if a: props(int(a[0]), int(a[1]) if len(a) > 1 else 0)
