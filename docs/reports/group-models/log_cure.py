"""Model of the group log. Two rule sets: "hld" (HLD 10.1, ALGORITHMS 13) and "m5b" (the draft).
state(ops, rules) is a pure function of the set of operations, so every member with the same set agrees."""
import hashlib, random, sys
OWNER, ADMIN, MEMBER, NONE = 3, 2, 1, 0
class Op:
    def __init__(s, author, dev, kind, target=None, val=None, parents=(), salt=0):
        s.author, s.dev, s.kind, s.target, s.val, s.parents, s.salt = author, dev, kind, target, val, tuple(parents), salt
        s.h = hashlib.blake2b(repr((author, dev, kind, target, val, tuple(sorted(p.h for p in parents)), salt)).encode(), digest_size=8).hexdigest()
        s.depth = 1 + max([p.depth for p in parents], default=0)
        s.anc = frozenset().union(*[p.anc | {p} for p in parents]) if parents else frozenset()
    def __eq__(s, o): return s.h == o.h
    def __hash__(s): return hash(s.h)
    def __repr__(s): return f"{s.author}/{s.dev}:{s.kind}({s.target},{s.val})"
def conc(a, b): return a != b and a not in b.anc and b not in a.anc
class St:
    def __init__(s): s.role, s.revoked, s.mute, s.addall, s.name, s.owner = {}, set(), set(), False, None, None
    def key(s): return (tuple(sorted(s.role.items())), tuple(sorted(s.revoked)), tuple(sorted(s.mute)), s.addall, s.name)
def allowed(o, st):
    r = st.role.get(o.author, NONE); t = st.role.get(o.target, NONE)
    if o.kind == "create": return True
    if o.kind == "revoke": return o.target == o.author and r > NONE     # val = the device, signed by the account key
    if (o.author, o.dev) in st.revoked: return False
    if r == NONE: return False
    if o.kind == "leave": return r != OWNER
    if o.kind == "add": return t == NONE and (r >= ADMIN or st.addall)
    if o.kind in ("remove", "mute", "unmute"): return t != NONE and t != OWNER and (r == OWNER or (r == ADMIN and t == MEMBER))
    if o.kind == "role": return r == OWNER and t in (MEMBER, ADMIN) or (r == ADMIN and t == MEMBER and o.val == ADMIN)
    if o.kind == "transfer": return r == OWNER and t in (MEMBER, ADMIN)
    if o.kind == "seen": return r > NONE
    if o.kind == "cut": return r == OWNER and o.target != o.author
    if o.kind in ("name", "policy"): return r >= ADMIN
    return False
def apply(o, st):
    k = o.kind
    if k == "create": st.role[o.author] = OWNER
    elif k == "add": st.role.setdefault(o.target, MEMBER)
    elif k == "remove": st.role.pop(o.target, 0); st.mute.discard(o.target)
    elif k == "leave":
        if st.role.get(o.author) != OWNER: st.role.pop(o.author, 0); st.mute.discard(o.author)
    elif k == "mute": st.mute.add(o.target)
    elif k == "unmute": st.mute.discard(o.target)
    elif k == "role": st.role[o.target] = o.val; st.mute.discard(o.target) if o.val == ADMIN else 0
    elif k == "transfer": st.role[o.author] = ADMIN; st.role[o.target] = OWNER
    elif k == "name": st.name = o.val
    elif k == "policy": st.addall = o.val
    elif k == "revoke": st.revoked.add((o.author, o.val))
def run(ops, rules, memo):
    """returns (state, applied set) for a set of ops closed under ancestry"""
    key = frozenset(ops)
    if key in memo: return memo[key]
    ops = sorted(ops, key=lambda o: (o.depth, o.h))
    ok = {}                                  # allowed by the state of its own ancestors, and all of that applied
    auth = {}
    for o in ops:
        st, _ = run(o.anc, rules, memo) if o.anc else (St(), set())
        auth[o] = st.role.get(o.author, NONE); ok[o] = (o.kind == "create" and not o.anc) or (o.anc and allowed(o, st))
    good = [o for o in ops if ok[o]]
    if rules == "hld":
        strip = ("remove", "mute", "role")
        applied = set()
        for o in good:                       # in the order of step 2; voided by a concurrent applied removal, demotion or mute
            v = any(conc(o, p) and p.kind in strip and p.target == o.author and (p.kind != "role" or p.val < auth[o]) for p in good if p != o and p.author != o.author)
            v = v or (o.kind == "add" and any(conc(o, p) and p.kind == "remove" and p.target == o.target for p in good))
            if not v: applied.add(o)
        # two owners' transfers: the lower hash
        tr = [o for o in applied if o.kind == "transfer"]
        for a in tr:
            for b in tr:
                if a in applied and b in applied and conc(a, b) and a.author == b.author and b.h < a.h: applied.discard(a)
    else:
        def rank(o):                         # 0 own devices and leaving, 1 owner, 2 admin, 3 member
            return 0 if o.kind in ("revoke", "leave", "create") else 1 if auth[o] == OWNER else 2 if auth[o] == ADMIN else 3
        tr = [o for o in good if o.kind == "transfer"]
        seen = {t: len({x.author for x in good if x.kind == "seen" and x.target == t.h and x.author not in (t.author, t.target)}) for t in tr}
        out = {a for a in tr if any(conc(a, b) and a.author == b.author and (seen[b], b.h) > (seen[a], a.h) for b in tr)}
        out |= {a for a in tr if any(conc(a, b) and b.kind == "leave" and b.author == a.target for b in good)}
        while True:                          # out only grows, so this ends
            applied, again = set(), None
            def right(o):                    # what the author may do, by what stands of the op's own ancestors
                st = St()
                for x in ops:
                    if x in applied and x in o.anc: apply(x, st)
                return allowed(o, st)
            for rk in range(4):
                for o in good:
                    if rank(o) != rk or o in out: continue
                    if rk > 0 and not right(o): continue
                    bad = False
                    for p in applied | {t for t in tr if t not in out}:
                        if not conc(o, p): continue
                        if p.kind == "revoke" and p.author == o.author and p.val == o.dev and o.kind not in ("revoke", "remove", "mute"): bad = True
                        if o.kind in ("revoke", "leave", "seen"): continue
                        if p.kind == "leave" and p.author == o.author and o.kind not in ("remove", "mute"): bad = True
                        if p.kind == "transfer" and p.author == o.author and auth[o] == OWNER: bad = True
                        if p.kind in ("remove", "mute", "cut") and p.target == o.author: bad = True
                        if p.kind == "role" and p.target == o.author and p.val < auth[o]: bad = True
                        if rank(p) == 1 and rank(o) >= 2 and p.target == o.target and p.kind in ("role", "transfer") and o.kind in ("remove", "mute", "role"): bad = True
                        if p.kind == "policy" and p.val is False and o.kind == "add" and auth[o] == MEMBER: bad = True
                        if o.kind == "add" and p.kind in ("remove", "leave") and (p.target if p.kind == "remove" else p.author) == o.target: bad = True
                        if o.kind == "unmute" and p.kind == "mute" and p.target == o.target: bad = True
                    if bad: continue
                    applied.add(o)
                    if o.kind in ("remove", "mute"):
                        hit = [p for p in applied if conc(o, p) and p.target == o.target and p.kind == ("add" if o.kind == "remove" else "unmute")]
                        if hit: again = hit; break
                if again: break
            if not again: break
            out |= set(again)
    st = St()
    for o in ops:
        if o in applied:
            apply(o, st)
    memo[key] = (st, applied)
    return memo[key]
def state(ops, rules): return run(frozenset(ops), rules, {})
def show(st): return {k: "?mao"[v] for k, v in sorted(st.role.items())}
def attacks():
    out = {}
    def base():
        c = Op("O", 1, "create"); ops = [c]; h = c
        for who in ("A", "B", "M", "N"):
            h = Op("O", 1, "add", who, parents=[h]); ops.append(h)
        h = Op("O", 1, "role", "A", ADMIN, [h]); ops.append(h)
        return ops, h
    for rules in ("hld", "m5b"):
        r = {}
        ops, h = base()                                               # 1 an admin leaves, then writes an old removal
        lv = Op("A", 1, "leave", parents=[h]); late = Op("A", 1, "remove", "M", parents=[h])
        r["admin left, then back-dates Remove(M)"] = "M" not in state(ops + [lv, late], rules)[0].role
        ops, h = base()                                               # 2 back-dated before B's promotion
        pr = Op("O", 1, "role", "B", ADMIN, [h]); late = Op("A", 1, "remove", "B", parents=[h])
        r["admin back-dates Remove(B) to before B became admin"] = "B" not in state(ops + [pr, late], rules)[0].role
        ops, h = base()                                               # 3 the ex-owner takes the group back
        t1 = Op("O", 1, "transfer", "M", parents=[h]); mm = [t1] + [Op(w, 1, "seen", t1.h, parents=[t1]) for w in ("A", "B", "N")]
        t2 = next(t for t in (Op("O", 1, "transfer", "A", parents=[h], salt=i) for i in range(10**6)) if t.h < t1.h)
        r["ex-owner forges a second transfer with a lower hash"] = state(ops + mm + [t2], rules)[0].role.get("M") != OWNER
        ops, h = base()                                               # 4 the ex-owner acts as the owner of before
        late = Op("O", 1, "remove", "A", parents=[h])
        r["ex-owner back-dates Remove(admin)"] = "A" not in state(ops + mm + [late], rules)[0].role
        ops, h = base()                                               # 5 stolen device, revoked
        rv = Op("A", 2, "revoke", "A", 1, [h]); late = Op("A", 1, "remove", "M", parents=[h])
        r["revoked device of an admin back-dates Remove(M)"] = "M" not in state(ops + [rv, late], rules)[0].role
        ops, h = base()                                               # 6 members could add, no longer
        p1 = Op("O", 1, "policy", None, True, [h]); p2 = Op("O", 1, "policy", None, False, [p1]); late = Op("M", 1, "add", "Z", parents=[p1])
        r["member back-dates Add(Z) to when members could add"] = "Z" in state(ops + [p1, p2, late], rules)[0].role
        ops, h = base()                                               # 7 the helper of a removed admin
        rm = Op("O", 1, "remove", "A", parents=[h]); z = Op("A", 1, "add", "Z", parents=[h]); y = Op("A", 1, "role", "Z", ADMIN, [z]); x = Op("Z", 1, "remove", "M", parents=[y])
        r["removed admin's hidden helper Z removes M"] = "M" not in state(ops + [rm, z, y, x], rules)[0].role
        ops, h = base()                                               # 8 the way of 7 with a revoked device
        rv = Op("A", 2, "revoke", "A", 1, [h])
        r["revoked device's hidden helper Z removes M"] = "M" not in state(ops + [rv, z, y, x], rules)[0].role
        out[rules] = r
    for k in out["hld"]: print(f"{k:58} HLD: {'works' if out['hld'][k] else 'fails':6} draft: {'works' if out['m5b'][k] else 'fails'}")
def rnd(seed, rules, n=120):
    """random partitions: devices act on what they have; returns ops"""
    g = random.Random(seed); acc = list("OABCDEFG"); c = Op("O", 1, "create"); have = {(a, d): {c} for a in acc for d in (1, 2)}; allops = {c}
    for i in range(n):
        who = g.choice(list(have)); mine = have[who]; heads = [o for o in mine if not any(o in x.anc for x in mine)]
        k = g.choice(["add", "add", "add", "add", "remove", "role", "role", "role", "role", "mute", "unmute", "leave", "transfer", "policy", "name", "revoke"])
        t = g.choice([a for a in acc if a != who[0]]) if k not in ("revoke",) else who[0]
        v = {"role": g.choice([ADMIN, MEMBER]), "policy": g.random() < .5, "name": i, "revoke": 3 - who[1]}.get(k)
        o = Op(who[0], who[1], k, t, v, sorted(heads, key=lambda x: x.h)[:8], i)
        st, _ = run(frozenset(o.anc), rules, {})
        if not allowed(o, st): continue
        mine.add(o); mine |= o.anc; allops.add(o); allops |= o.anc
        if g.random() < .6:
            b = g.choice(list(have)); have[b] |= mine
    return allops
def props(rules, runs, first=0):
    bad = {"not one owner": 0, "late op of somebody who lost the right changed something": 0, "a hidden helper of such a person changed something": 0}
    late_tries = 0
    for s in range(first, first + runs):
        ops = rnd(s, rules); st, ap = state(ops, rules)
        if sum(v == OWNER for v in st.role.values()) != 1: bad["not one owner"] += 1
        g = random.Random(s)
        for p in [p for p in ap if p.kind in ("remove", "leave", "revoke")]:
            who = p.target if p.kind == "remove" else p.author
            if who in st.role and p.kind != "revoke": continue        # is back in
            dev = p.val if p.kind == "revoke" else 1
            pst, _ = run(p.anc, rules, {})
            for k, t, v in [("remove", x, None) for x in "ABCDEFG"] + [("add", "Z", None), ("name", None, "evil"), ("role", "B", ADMIN)]:
                o = Op(who, dev, k, t, v, p.parents, 99)
                if t == who or not allowed(o, pst): continue
                late_tries += 1
                q = Op(who, dev, "add", "Z", None, p.parents, 98); q2 = Op(who, dev, "role", "Z", ADMIN, [q], 98); q3 = Op("Z", 1, k, t, v, [q2], 98)
                if pst.role.get(who, NONE) >= ADMIN and "Z" not in pst.role and t != "Z" and state(ops | {q, q2, q3}, rules)[0].key() != st.key(): bad["a hidden helper of such a person changed something"] += 1; break
                if state(ops | {o}, rules)[0].key() != st.key(): bad["late op of somebody who lost the right changed something"] += 1; break
    print(rules, "runs", runs, "late ops tried", late_tries, bad)
if __name__ == "__main__":
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 300; first = int(sys.argv[2]) if len(sys.argv) > 2 else 0
    if not first: attacks(); props("hld", n)
    props("m5b", n, first)
    # delivery order: a device that takes the ops one by one, in any order, parking those whose parents are missing
    diff = 0
    for s in range(300):
        ops = list(rnd(s, "m5b")); want = state(ops, "m5b")[0].key(); g = random.Random(s)
        for _ in range(3):
            g.shuffle(ops); have, parked = set(), list(ops)
            while parked:
                o = next(x for x in parked if x.anc <= have); parked.remove(o); have.add(o)
            diff += state(have, "m5b")[0].key() != want
    print("900 deliveries in random order, states that differ:", diff)
