"""Whose key has an operation? docs/spec/M5b-layouts.md 4.3, as a small model.   python whose_key.py [N]
A cheat who is in the group (admin, or a member while members may add) wants an app to take one of their keys for somebody else's device.
Keys are names: 'phone' is the true key of the device 'phone', 'phone!' one of the cheat's. A session tells the true one, always.
Not in it: which operations count (reigns.py), signatures as such, time."""
import random, sys, itertools
TRUE = {"O": ["o1", "o2"], "V": ["v1", "v2"], "M": ["m1", "m2"], "X": ["x1", "x2"]}        # accounts and the devices in their manifests; X cheats
# claims, as they stand in the log:
#   ("add", account, join, by)                    an Add with this join key; its seed is known to `by` and to who got the welcome
#   ("dev", account, signer, join or None, keys)  a Devices of the account, signed with the operation key `signer`, and with a join key if one is named
def known(log, first, heard, rule="spec"):
    """keys that an app takes: {(account, device): set of keys}. first: ("O", "o1"), who made the group. heard: devices whose Hello it had."""
    k = {}; take = lambda a, d, key: (k.setdefault((a, d), set()).add(key))
    sess = set()                                                          # what rests on a session or on Create
    a0, d0 = first; take(a0, d0, d0); sess.add((a0, d0, d0))
    for a, d in heard: take(a, d, d); sess.add((a, d, d))
    joins = {c[1]: {x[3] for x in log if x[0] == "dev" and x[1] == c[1] and x[3]} for c in log}
    adds = {(c[1], c[2]) for c in log if c[0] == "add"}
    dev = [c for c in log if c[0] == "dev" and all(d in TRUE[c[1]] for d in c[4])]       # the manifest says which devices there are
    while True:
        n = sum(map(len, k.values())) + len(sess)
        for _, a, signer, join, keys in dev:
            two = len(joins[a]) > 1 or a == a0
            by_sess = any((a, d, signer) in sess for d in TRUE[a])
            by_any = any(signer in k.get((a, d), ()) for d in TRUE[a])
            ok = by_sess or (not two and by_any) or (join and (a, join) in adds and (rule == "join" or not two))
            if rule == "join": ok = ok or by_any
            if ok:
                for d, key in keys.items():
                    if any(h == (a, d) for h in heard) and key != d and rule == "spec": continue   # its own word stands
                    take(a, d, key)
                    if by_sess: sess.add((a, d, key))
        if n == sum(map(len, k.values())) + len(sess): return k
def honest(g):
    """a log without a cheat's claims: who was added by whom, which devices they named, a device that came later"""
    log = [("dev", "O", "o1", None, {"o1": "o1"})]
    if g.random() < .6: log.append(("dev", "O", "o1", None, {"o1": "o1", "o2": "o2"}))
    for a, by in (("V", g.choice("OX")), ("M", g.choice("OV")), ("X", "O")):
        ds = TRUE[a]; j = f"join-{a}-{by}"; log.append(("add", a, j, by))
        s = g.choice(ds); some = {d: d for d in ds if d == s or g.random() < .5}; log.append(("dev", a, s, j, some))
        if g.random() < .5: log.append(("dev", a, s, None, {d: d for d in ds}))
    return log
def cheat(g, log):
    out = []
    for _ in range(g.choice([1, 1, 2, 3])):
        a = g.choice("OVM"); j = f"cheat-{g.randrange(3)}"
        mine = [c for c in log if c[0] == "add" and c[1] == a and c[3] == "X"]           # added by the cheat: that seed they know anyway
        if mine and g.random() < .5: j = mine[0][2]
        else: out.append(("add", a, j, "X"))
        ds = g.sample(TRUE[a], g.choice([1, 2])); out.append(("dev", a, ds[0] + "!", j, {d: d + g.choice(["!", "!", ""]) for d in ds}))
        if g.random() < .4: out.append(("dev", a, ds[0] + "!", None, {d: d + "!" for d in TRUE[a]}))
    return out
def run(n, rule):
    first = ("O", "o1"); st = dict(logs=0, owner=0, other=0, adder=0, lost=0, late=0, differ=0); ex = {}
    for s in range(n):
        g = random.Random(s); h = honest(g); c = cheat(g, h); log = h + c; g.shuffle(log); st["logs"] += 1
        devs = [(a, d) for a in "OVM" for d in TRUE[a]]; heard = [x for x in devs if g.random() < .3]
        k = known(log, first, heard, rule)
        added_by_x = {x[1] for x in h if x[0] == "add" and x[3] == "X"}
        for (a, d), ks in k.items():
            if any(q.endswith("!") for q in ks):
                kind = "owner" if a == "O" else "adder" if a in added_by_x else "other"; st[kind] += 1; ex.setdefault(kind, s)
        # with a session to every device of whoever is in doubt, is every true key known and no false one?
        full = known(log, first, devs, rule)
        # an app to which one honest account's own word hasn't come yet
        part = [c for c in log if not (c in h and c[0] == "dev" and c[1] == "V")]
        st["early"] = st.get("early", 0) + any(q.endswith("!") for (a, d), ks in known(part, first, [], rule).items() if a == "V" for q in ks)
        st["early_owner"] = st.get("early_owner", 0) + any(q.endswith("!") for (a, d), ks in known(part, first, [], rule).items() if a == "O" for q in ks)
        st["late"] += any(q.endswith("!") for ks in full.values() for q in ks)
        st["lost"] += any(d not in full.get((a, d), ()) for a, d in devs)
        st["differ"] += known(sorted(log, key=str), first, devs, rule) != full
    return st, ex
# owner, other, adder: a false key taken for the first owner's device, somebody else's, somebody's whom the cheat had added
# late: false keys left once there is a session with everybody. lost: true ones missing then. early: V's own word hasn't come yet
if __name__ == "__main__":
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 20000
    for rule, name in (("join", "every join key counts"), ("spec", "4.3 as it stands")):
        st, ex = run(n, rule); print(f"{name}: {st}  first cases {ex}")
