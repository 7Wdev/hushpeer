"""Whose key has an operation? The second draft of docs/spec/M5b-layouts.md 4.3, as a small model. The third is in key_lists.py.   python whose_key.py [N]
A cheat who is in the group (admin, or a member while members may add) wants an app to take one of their keys for somebody else's device.
Keys are names: 'phone' is the true key of the device 'phone', 'phone!' one of the cheat's. A session tells the true one, always.
Not in it: which operations count (reigns.py), signatures as such, time."""
import random, sys
TRUE = {"O": ["o1", "o2"], "V": ["v1", "v2"], "M": ["m1", "m2"], "X": ["x1", "x2"]}        # accounts and the devices in their manifests; X cheats
# claims, as they stand in the log:
#   ("add", account, join, by)                    an Add with this join key; its seed is known to `by` and to who got the welcome
#   ("dev", account, signer, join or None, keys)  a Devices of the account, signed with the operation key `signer`, and with a join key if one is named
def known(log, first, heard, rule="first"):
    """keys that an app takes: {(account, device): set of keys}. log: in the order in which it came. first: ("O", "o1"), who made the group.
    heard: devices whose Hello it had. rule: every (each join key counts), two (sixth draft: with two join keys only sessions), first (now)"""
    dev = [c for c in log if c[0] == "dev" and all(d in TRUE[c[1]] for d in c[4])]       # the manifest says which devices there are
    adds = {(c[1], c[2]) for c in log if c[0] == "add"}; order = {}
    for c in dev:
        if c[3] and (c[1], c[3]) in adds and c[3] not in order.setdefault(c[1], []): order[c[1]].append(c[3])
    k = {}
    for a in TRUE:
        own = {d for x, d in heard if x == a} | ({first[1]} if a == first[0] else set())   # known by a session, or by Create
        js = order.get(a, [])
        if a == first[0] and rule != "every": js = []
        elif rule == "two": js = js if len(js) < 2 else []
        elif rule == "first":
            js = js[:1]
            if any(d in own and key != d for c in dev if c[1] == a and c[3] in js for d, key in c[4].items()): js = []   # a session said otherwise
        t = {d: {d} for d in own}
        while True:
            n = sum(map(len, t.values()))
            for _, x, signer, join, keys in dev:
                if x == a and (join in js or any(signer in v for v in t.values())):
                    for d, key in keys.items():
                        if d not in own: t.setdefault(d, set()).add(key)
            if n == sum(map(len, t.values())): break
        for d, v in t.items(): k[(a, d)] = v
    return k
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
    first = ("O", "o1"); devs = [(a, d) for a in "OVM" for d in TRUE[a]]
    st = dict.fromkeys(("logs", "silenced", "false", "false, not heard of yet", "healed not", "lost with sessions", "two apps apart"), 0)
    for s in range(n):
        g = random.Random(s); h = honest(g); c = cheat(g, h); st["logs"] += 1; byx = {x[1] for x in h if x[0] == "add" and x[3] == "X"}
        bad = lambda k, who: any(q.endswith("!") for (a, d), v in k.items() if a in who for q in v)
        before = known(h, first, [], rule)
        # everybody honest has been heard of before the cheat begins, in any order among the cheat's own claims
        g.shuffle(c); k = known(h + c, first, [], rule)
        st["silenced"] += any(not v <= k.get(x, set()) for x, v in before.items()); st["false"] += bad(k, set("OVM") - byx)
        # V's own word comes last
        v = [x for x in h if x[0] == "dev" and x[1] == "V"]; late = [x for x in h if x not in v] + c + v
        st["false, not heard of yet"] += bad(known(late, first, [], rule), set("OVM") - byx)
        # with a session to everybody, whatever the order was
        x, y = (known(g.sample(h + c, len(h + c)), first, devs, rule) for _ in "12")
        st["healed not"] += bad(x, "OVM"); st["lost with sessions"] += any(d not in x.get((a, d), ()) for a, d in devs); st["two apps apart"] += x != y
    return st
# silenced: a true key that was known isn't any more, after the cheat's claims. false: a cheat's key taken for somebody whom the cheat hadn't added
if __name__ == "__main__":
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 20000
    for rule, name in (("every", "every join key counts"), ("two", "sixth draft"), ("first", "4.3 now, from orch")): print(f"{name:24}{run(n, rule)}")
