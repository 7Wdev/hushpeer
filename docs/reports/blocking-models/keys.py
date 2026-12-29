"""No key, no entry (docs/spec/M5c-blocking.md, section 3). Times are in days.

Every copy of V's link is a key of its own. V's devices can tell a real key from a made-up one without a list, and a made-up one
opens nothing. So Tom doesn't come back by being patient, he needs a key that he hasn't used up. Kinds of keys:
  personal  given to somebody by V. Used by a pest: it's dead (V can make it a public one instead)
  group     being in a common group. Used by a pest: whoever V has never written to alone can't write to V alone, until V does
  friend    a friend's introduction, for one person. Used by a pest: that friend's introductions need V's own key for 90 days, then a year
  public    a copy that stands in public. Used by a pest: it leads through the door (turnstile.py)
The key by which Tom himself once came is used up from the block on.

  python keys.py            needs numpy (turnstile.py); under a minute
"""
import collections, random, statistics as S, sys
from turnstile import raised, FIRST, CAP
import ways

REST = (90.0, 365.0)
# How honest newcomers come (assumed, as in ways.py; who had a link without a mark has one from V or from a public place now)
MIX = {"no public link": dict(friend=.45, given=.45, group=.10), "also a public link": dict(friend=.40, given=.40, group=.10, public=.10),
       "mostly a public link": dict(friend=.10, given=.15, group=.10, public=.65)}

def world(seed, mix, leaks=1, fooled=1, groups_with_tom=1, publics=None, T=365.0, stop=None, away=0.0):
    """A year with a Tom who never gives up. leaks: keys that V gave to others and that reach him."""
    r = random.Random(seed); publics = (2 if "public" in mix else 0) if publics is None else publics
    keys = [(0.0, "group", g) for g in range(groups_with_tom)] + [(r.expovariate(1 / 30), "public", p) for p in range(publics)]
    keys += [(r.uniform(0, T), "given", f"leak{i}") for i in range(leaks)] + [(r.uniform(0, 90) + 90 * k, "friend", f) for f in range(fooled) for k in range(5)]
    void = {}; door = {}; fool = collections.defaultdict(list); w = 0.0; last = -1e9; n = 0; shut = []; by = collections.Counter(); t = 0.0
    rests = lambda f, t: any(x <= t < x + REST[min(k, 1)] for k, x in enumerate(fool[f]))
    while stop is None or n < stop:
        c = []
        for a, k, i in keys:
            at = max(t, a)
            if (k, i) in void or k == "friend" and rests(i, at): continue
            if (k, i) in door: at = max(at, last + w)
            c.append((at, k, i, a))
        if not c: break
        t, k, i, a = min(c, key=lambda x: x[0])
        if t > T: break
        n += 1; by[k] += 1
        if k == "friend": fool[i].append(t); keys.remove((a, k, i))
        elif k == "public":
            door.setdefault((k, i), t); w = raised(w, t - last); last = t; shut.append((t, t + w))
        else: void[(k, i)] = t
        t += away
    waits = []; blocked = 0; q = random.Random(seed + 10 ** 6); N = 300
    for _ in range(N):
        a = q.uniform(0, T); k = q.choices(list(mix), list(mix.values()))[0]; x = 0.0
        i = {"friend": q.randrange(20), "given": "somebody's", "group": q.randrange(3), "public": q.randrange(max(1, publics))}[k]
        if k == "friend" and rests(i, a) or void.get((k, i), 1e9) <= a: blocked += 1; continue      # needs V, or somebody who knows V
        if door.get((k, i), 1e9) <= a:
            for s, e in shut:
                if s <= a < e: x = e - a
        waits.append(x)
    return n, by, [x for x in waits], blocked / N

def row(name, mix, **kw):
    x = [world(s, mix, **kw) for s in range(200)]; ws = [y for _, _, a, _ in x for y in a]; tot = 200 * 300
    by = collections.Counter()
    for _, b, _, _ in x: by.update(b)
    return (S.mean(n for n, *_ in x), max(n for n, *_ in x), 100 * sum(y > 0 for y in ws) / tot, sum(ws) / tot, 100 * S.mean(b for *_, b in x), {k: round(v / 200, 1) for k, v in by.items()})

if __name__ == "__main__":
    ok = True
    def show(name, good):
        global ok; ok &= bool(good); print(f"   {'holds ' if good else 'BROKEN'} {name}")
    print("1. A year with a Tom who never gives up. One key that V gave to somebody reaches him, he fools one friend whenever he can, one common group")
    for name, mix in MIX.items():
        a = row(name, mix); print(f"   {name:22} he comes {a[0]:4.1f} times, {a[1]:2} at most {a[5]};  honest newcomers: {a[2]:4.1f} % wait ({a[3]:4.1f} days on average over all), {a[4]:3.1f} % need a new key")
    print("2. Nobody gives him a key and nobody is fooled")
    for name, mix in MIX.items():
        a = row(name, mix, leaks=0, fooled=0, groups_with_tom=0); print(f"   {name:22} he comes {a[0]:4.1f} times, {a[1]:2} at most;  {a[2]:4.1f} % wait")
    show("without a public link, a common group and help he never comes back", all(world(s, MIX["no public link"], leaks=0, fooled=0, groups_with_tom=0)[0] == 0 for s in range(300)))
    print("3. What each kind of key is worth to him in a year (no public link)")
    for name, kw in (("5 keys that V gave to others", dict(leaks=5, fooled=0, groups_with_tom=0)), ("20 of them", dict(leaks=20, fooled=0, groups_with_tom=0)),
                     ("5 fooled friends", dict(leaks=0, fooled=5, groups_with_tom=0)), ("3 common groups", dict(leaks=0, fooled=0, groups_with_tom=3))):
        a = row(name, MIX["no public link"], **kw); print(f"   {name:30} {a[0]:4.1f} times, {a[1]} at most;  {a[2]:.1f} % wait, {a[4]:.1f} % need a new key")
    print("4. Against the versions before, the same person (also a public link; one key passed on, one friend fooled)")
    for name, marks, f, c in (("version 14, one door for all strangers", False, 10 / 1440, 30.0), ("version 16, ways", True, FIRST, CAP)):
        x = [ways.world(s, ways.PRIVATE, marks, f, c) for s in range(150)]; ws = [y for _, a in x for y in a]
        print(f"   {name:42} {S.mean(n for n, _ in x):4.1f} times;  {100*sum(y > 0 for y in ws)/len(ws):4.1f} % wait, {S.mean(ws):4.1f} days on average over all")
    for nm in ("also a public link", "no public link"):
        a = row("", MIX[nm]); print(f"   {'keys, ' + nm:42} {a[0]:4.1f} times;  {a[2]:4.1f} % wait, {a[3]:4.1f} days on average over all, {a[4]:.1f} % need a new key")
    print("\nall hold" if ok else "\nBROKEN"); sys.exit(not ok)
