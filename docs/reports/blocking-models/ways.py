"""Every way in has a memory (docs/spec/M5c-blocking.md, section 3.4). Times are in days.

turnstile.py knows two kinds of newcomers: introduced or not. Here each copy of V's link carries a mark that says which copy it
is, so V's devices know by which way somebody came. A way is free until V says of somebody who came by it "this one keeps coming
back". From then on it leads through the door, and the others stay free. A link without a mark always leads through the door.

  python ways.py            needs numpy (turnstile.py); under a minute
"""
import math, random, statistics as S, sys
from turnstile import faded, door, raised as door_raised, FACTOR, HALF, MIN

REST = (90.0, 365.0)                 # a friend whom Tom has fooled: their introductions are a plain link's for so long, the second time a year

def raised(w, quiet, first, cap): return min(cap, max(first, FACTOR * faded(w, quiet)))

# How honest newcomers come (assumed): sent by a friend, given the link by V, in a common group, from a public copy, without a mark
FIRST, CAP = 2 / 24, 60.0            # version 15, as in turnstile.py
PRIVATE = dict(friend=.40, given=.35, group=.10, public=.10, bare=.05)
PUBLIC  = dict(friend=.10, given=.10, group=.10, public=.60, bare=.10)

def world(seed, mix, marks, first, cap, fooled=1, leaks=1, T=365.0, tom=True, stop=None, groups=3, publics=2):
    """One year with a Tom who comes back whenever and however he can. Returns his comebacks and the waits of honest newcomers."""
    r = random.Random(seed); w = 0.0; last = -1e9; n = 0; shut = []; burnt = {}            # way -> since when
    ways = [(0.0, "bare", None), (0.0, "given", "his own")]                                 # what Tom has: V's link as he got it, bare or not,
    ways += [(0.0, "group", 0)]                                                             # a group that both are in,
    ways += [(r.expovariate(1 / 30), "public", i) for i in range(publics)]                  # public copies, when he finds them,
    ways += [(r.uniform(0, T), "given", f"leak{i}") for i in range(leaks)]                  # copies that somebody passes on to him,
    ways += [(r.uniform(0, 90) + 90 * k, "friend", i) for i in range(fooled) for k in range(5)]    # friends of V's whom he fools, again and again
    fool = {}                                                                               # friend -> times of the comebacks by them
    def rests(i, t): return any(x <= t < x + (REST[min(k, 1)] if marks else REST[0]) for k, x in enumerate(fool.get(i, ())))
    def free(kind, i, t):
        if kind == "friend": return not rests(i, t)
        return marks and kind != "bare" and (kind, i) not in burnt
    t = 0.0
    while tom and (stop is None or n < stop):
        now = [(max(t, a), k, i) for a, k, i in ways if (k, i) not in burnt]
        cand = [x for x in now if free(x[1], x[2], x[0])]
        cand += [(max(t, last + w), "bare", None)]
        t, k, i = min(cand, key=lambda x: x[0])
        if t > T: break
        if k == "friend": ways.remove(next(x for x in ways if x[1:] == (k, i) and x[0] <= t)); fool.setdefault(i, []).append(t)
        n += 1; w = raised(w, t - last, first, cap); last = t; shut.append((t, t + w))
        if k != "friend": burnt[(k, i)] = t
        if n == 1 and marks: burnt[("given", "his own")] = burnt[("group", 0)] = t         # V's app knows by which ways he can come
    waits = []; q = random.Random(seed + 10 ** 6)
    for _ in range(300):
        a = q.uniform(0, T); kind = q.choices(list(mix), list(mix.values()))[0]
        i = {"friend": q.randrange(20), "given": "somebody's", "group": q.randrange(groups), "public": q.randrange(publics), "bare": None}[kind]
        if kind == "friend": f = not rests(i, a)
        else: f = marks and kind != "bare" and not burnt.get((kind, i), 1e9) <= a
        x = 0.0
        if not f:
            for s, e in shut:
                if s <= a < e: x = e - a
        waits.append(x)
    return n, waits

def table(mix, name, **kw):
    print(f"   {name}")
    for label, marks, first, cap in (("version 14: one door for all strangers, 30 days", False, 10 * MIN, 30.0),
                                     ("ways, the same door", True, 10 * MIN, 30.0),
                                     ("ways, 2 hours to 60 days (version 15)", True, FIRST, CAP),
                                     ("ways, 2 hours to 90 days", True, FIRST, 90.0)):
        x = [world(s, mix, marks, first, cap, **kw) for s in range(150)]; ws = [y for _, a in x for y in a]
        early = kw.get("stop")
        print(f"      {label:50} Tom {S.mean(n for n, _ in x):5.1f} times, {max(n for n, _ in x):3} at most   honest: {100*sum(y > 0 for y in ws)/len(ws):5.2f} % wait,"
              f" {S.mean(ws):6.2f} days on average over all, {S.mean([y for y in ws if y > 0] or [0]):5.1f} for who waits")

def devices(seed, on, mail, T=365.0, step=5 * MIN):
    """V's phone and PC as in turnstile.py. A device that comes on reads its mailbox first, where the other's ops lie; it reaches it
    in a share `mail` of the cases, and otherwise lets strangers in only after an hour."""
    r = random.Random(seed); known = [set(), set()]; box = set(); up = [True, True]; ready = [0.0, 0.0]; n = 0; t = 0.0; reach = [True, True]
    flip = [r.expovariate(1), r.expovariate(1)]; state = [(0.0, -1e9)] * 2
    while t < T:
        t += step
        for d in (0, 1):
            if t > flip[d]:
                up[d] = not up[d]; flip[d] = t + r.expovariate(1 / (0.5 * (on[d] if up[d] else 1 - on[d]) + 1e-9))
                if up[d]: reach[d] = r.random() < mail; ready[d] = t if reach[d] else t + 1 / 24
        for d in (0, 1):
            if up[d] and reach[d] and known[d] != box: box |= known[d]; known[d] = set(box); state[d] = door(known[d], CAP)
        for d in (0, 1):
            w, last = state[d]
            if up[d] and t >= ready[d] and t >= last + w:
                n += 1; known[d] = known[d] | {("in", t, n), ("tom", t, n)}; state[d] = door(known[d], CAP)
                if reach[d]: box |= known[d]
                if up[1 - d] and reach[1 - d]: known[1 - d] = set(box | known[1 - d]); state[1 - d] = door(known[1 - d], CAP)
    return n

# The line that helps V decide: "the third stranger you've blocked in two days; usually it's one in three months"
def poisson_tail(k, m):
    p = math.exp(-m); s = 0.0
    for i in range(k): s += p; p *= m / (i + 1)
    return max(0.0, 1 - s)
def odd(blocks, now, level):
    """Is this block of a stranger one too many in a short time, by V's own habit? From the times of V's earlier blocks of strangers."""
    old = [b for b in blocks if now - 365 <= b < now - 14]; rate = (len(old) + 1) / 351
    new = sorted((b for b in blocks if now - 14 <= b < now), reverse=True)
    return any(poisson_tail(k, rate * max(now - b, 1 / 24)) < level / 3 for k, b in enumerate(new[:6], 1))

if __name__ == "__main__":
    ok = True
    def show(name, good):
        global ok; ok &= bool(good); print(f"   {'holds ' if good else 'BROKEN'} {name}")
    print("1. A Tom who never gives up for a year, finds V's public copies, gets one copy passed on, and fools one friend whenever he can")
    table(PRIVATE, "a private person: 40 % sent by friends, 35 % given the link by V, 10 % group, 10 % public copy, 5 % without a mark")
    table(PUBLIC, "somebody with a public profile: 60 % from there")
    print("2. The same, and he gives up after three comebacks"); table(PRIVATE, "a private person", stop=3)
    print("3. Many copies in his hands (private person)")
    for l in (0, 5, 20):
        x = [world(s, PRIVATE, True, FIRST, CAP, leaks=l) for s in range(150)]; print(f"   {l:3} copies passed on to him in a year: {S.mean(n for n, _ in x):5.1f} comebacks, {max(n for n, _ in x)} at most")
    base = max(world(s, PRIVATE, True, FIRST, CAP, leaks=0, fooled=0)[0] for s in range(150))
    show("a copy costs V one comeback at most, and a fooled friend two in a year", all(world(s, PRIVATE, True, FIRST, CAP, leaks=l, fooled=f)[0] <= base + l + 2 * f for s in range(150) for l in (0, 5) for f in (0, 2)))
    print("4. No Tom: nobody waits"); show("none of 45 000 honest newcomers waits", all(y == 0 for s in range(150) for y in world(s, PRIVATE, True, FIRST, CAP, tom=False)[1]))
    print("5. The line at a block, by V's own habit: how often is it there without any Tom, and when does it come with one?")
    for perweek, share in ((1, .05), (1, .1), (2, .1), (3, .2), (7, .1)):
        false = tot = 0; hit = []
        for s in range(120):
            r = random.Random(s); b = []; t = 0.0
            while (t := t + r.expovariate(perweek * share / 7)) < 1095:
                if t > 365: tot += 1; false += odd(b, t, .01)
                b.append(t)
            t = 1095.0; c = list(b)
            for k in range(1, 9):
                if odd(c, t, .01): hit.append(k); break
                c.append(t); t += r.expovariate(1 / 0.5)                # he is back after half a day on average
            else: hit.append(9)
        print(f"   {perweek} strangers a week, V blocks {share:3.0%}: there at {100*false/max(1,tot):4.1f} % of V's everyday blocks ({false/120/2:.2f} a year); with Tom from his comeback number {S.median(hit):.0f} on, {sorted(hit)[int(.9*len(hit))]} in nine of ten cases")
    print("6. V's phone and PC (with the door alone)")
    for mail in (0.0, .95, 1.0):
        x = [devices(s, (0.95, 0.4), mail) for s in range(8)]; y = [devices(s, (0.5, 0.5), mail) for s in range(8)]
        print(f"   a device that comes on reads its mailbox first in {100*mail:3.0f} % of the cases: {S.mean(x):4.1f} comebacks, {max(x)} at most; both on half of the time: {S.mean(y):4.1f}, {max(y)} at most")
    print("7. Tom fills the places of strangers whom V hasn't answered with silent accounts: who of the others, not sent by friends, gets in at once?")
    rest = {k: v for k, v in PRIVATE.items() if k != "friend"}; tot = sum(rest.values())
    for name, his in (("V's link without a mark, and one common group", rest["bare"] + rest["group"] / 3), ("and both public copies", rest["bare"] + rest["group"] / 3 + rest["public"])):
        print(f"   he has {name}: 20 places for all: none; 20 for each way: {100*(1-his/tot):.0f} %")
    print("\nall hold" if ok else "\nBROKEN"); sys.exit(not ok)
