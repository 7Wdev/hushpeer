"""The door that sets its own price (docs/spec/M5c-blocking.md, section 3.3). Times are in days.

Somebody whom nobody has introduced comes in at once, until V says of one of them "this one keeps coming back".
Then the door is shut for such people for a while: 12 times as long at each comeback, half as long after each
30 quiet days. All of it is worked out by V's own devices from what V did, so there is nobody to trust, to fool
or to ask. With orch's cures (8201878471): V's word and not every block, and a clock that runs ahead. Version 15: 2 hours to 60 days.

  python turnstile.py           needs numpy; under a minute
"""
import collections, math, random, sys
import numpy as np

MIN = 1 / 1440
FIRST, FACTOR, CAP, HALF = 120 * MIN, 12.0, 60.0, 30.0    # DOOR_FIRST, DOOR_FACTOR, DOOR_MAX, DOOR_HALF
OPEN_CAP = 60 * MIN                                        # DOOR_MAX of a link that many strangers use

def faded(w, quiet): return w * 0.5 ** (quiet / HALF)
def raised(w, quiet, cap=CAP): return min(cap, max(FIRST, FACTOR * faded(w, quiet)))
def gap(w): return min(1.0, w) if w >= FIRST else 0.0       # while the trouble is remembered they come in one by one, this far apart

def door(ops, cap=CAP):
    """(wait, time of the last rise) from the set of V's ops, in whatever order they came: "in" and "tom" (V says that this one
    keeps coming back) with the time and the account, and "heard": when the first device got an op of that account from the future."""
    came, tom, heard = {}, {}, {}
    for kind, t, a in ops:
        d = {"in": came, "tom": tom, "heard": heard}[kind]; d[a] = min(t, d.get(a, 1e9))
    at = lambda d, a: min(d.get(a, -1e9), heard.get(a, 1e9))
    w = 0.0; last = -1e9
    for t, a in sorted((at(tom, a), a) for a in tom):
        if at(came, a) >= last: w = raised(w, t - last, cap); last = t      # one rise for all who came in before the last one
    return w, last

def stubborn(T, tap=lambda: 0.0, cap=CAP, power=None):
    """The times of the comebacks of a Tom who is there whenever the door opens. power: the door is paid in work, and he has that many phones."""
    t = 0.0; ts = [0.0]; w = 0.0; last = -1e9
    while True:
        b = t + tap(); w = raised(w, b - last, cap); last = b
        t = b + (w if power is None else max(MIN / 6, w / power))
        if t > T: return ts
        ts.append(t)

def best(T, step=1.0):
    """The most that any Tom can do who chooses freely when to come: all choices, backwards, every rounding in his favour."""
    ws = np.unique(np.r_[FIRST * np.geomspace(1, CAP / FIRST, 160), CAP]); lw = np.log(ws); N = int(T / step) + 1
    f = np.zeros((N, len(ws)))                       # comebacks in the days that are left, just after a block, with the wait ws[j]
    for i in range(1, N):
        left = i * step
        for j in range(len(ws) - 1, -1, -1):
            w = ws[j]
            if w > left: continue
            g = np.r_[w, np.arange(math.ceil(w / step) * step, left + 1e-9, step)]
            nw = np.minimum(CAP, np.maximum(FIRST, FACTOR * w * 0.5 ** (g / HALF)))
            k = np.maximum(0, np.searchsorted(lw, np.log(nw) - 1e-9, "right") - 1)
            r = np.minimum(i, np.ceil((left - g) / step - 1e-9).astype(int))
            v = [1 + f[a, b] for a, b in zip(r, k) if a < i or b > j]
            f[i, j] = max(v) if v else 1 + f[i - 1, j]
    return 1 + f[-1, 0]

def tries(T, M=200_000):
    rng = np.random.default_rng(1); w = np.full(M, FIRST); t = np.zeros(M); n = np.ones(M, int); on = np.ones(M, bool)
    style = rng.choice([0.0, 0.1, 0.5, 1.0], M); scale = rng.choice([1.0, 10.0, 30.0, 60.0, 120.0], M)
    while on.any():
        g = w + np.where(rng.random(M) < style, rng.exponential(scale), 0.0); on = on & (t + g <= T)
        n[on] += 1; w = np.where(on, np.minimum(CAP, np.maximum(FIRST, FACTOR * w * 0.5 ** (g / HALF))), w); t = np.where(on, t + g, t)
    return n.max()

def honest(k, T=365.0, cap=CAP):
    """What a stranger pays who comes at any moment of that year: share of it shut, mean wait, longest wait."""
    ts = stubborn(T, cap=cap)[:k]; w = 0.0; last = -1e9; shut = []
    for t in ts: w = raised(w, t - last, cap); last = t; shut.append(w)
    left = [min(w, T - t) for w, t in zip(shut, ts)]
    return len(ts), sum(left) / T, sum(w * l - l * l / 2 for w, l in zip(shut, left)) / T, max(shut, default=0)

def law(N, T): return T / (2 * (N + 1))       # see 4

PLACES, PLACE_FOR = 20, 7.0                    # strangers whom V hasn't answered: so many at a time, each for so long

def patient(seed, q, quiet, places=True, sweep=True, T=365.0):
    """Tom lets accounts in quietly for `quiet` days whenever the door is open, and then uses them one after another. V takes a
    share q of them for real people and answers. At a block all whom V hasn't really talked to go back to the door; sweep: at the
    second "friend" who turns out to be him, V sends back everybody who has come as a stranger since."""
    r = random.Random(seed); t = 0.0; w = 0.0; last = -1e9; blocks = 0
    while t < T:
        t = max(t, last + w); end = min(T, t + quiet); inside = []; new = collections.deque()
        while t <= end and t < T:
            while new and new[0] + PLACE_FOR <= t + 1e-9: new.popleft()
            if places and len(new) >= PLACES: t = new[0] + PLACE_FOR; continue
            a = r.random() < q; inside.append(a)
            if not a: new.append(t)
            t += max(1 / 20, gap(faded(w, t - last)))
            if quiet == 0: break
        t = min(t, T); rose = False; friends = 0
        for a in sorted(inside):
            if rose and not a or sweep and friends >= 2: continue
            t += 1 / 24
            if t > T: break
            blocks += 1; friends += a
            if not rose: w = raised(w, t - last); last = t; rose = True
    return blocks

def two_devices(seed, on, T=365.0, step=5 * MIN):
    """V's phone and PC, each on for a part of the time, tell each other what they know while both are on. Tom tries both, all the time."""
    r = random.Random(seed); known = [set(), set()]; state = [(0.0, -1e9)] * 2; up = [True, True]; n = 0; t = 0.0
    flip = [r.expovariate(1), r.expovariate(1)]
    while t < T:
        t += step
        for d in (0, 1):
            if t > flip[d]: up[d] = not up[d]; flip[d] = t + r.expovariate(1 / (0.5 * (on[d] if up[d] else 1 - on[d]) + 1e-9))
        if all(up) and known[0] != known[1]:
            u = known[0] | known[1]; known = [set(u), set(u)]; state = [door(u)] * 2
        for d in (0, 1):
            w, last = state[d]
            if up[d] and t >= last + w: n += 1; known[d] |= {("in", t, n), ("tom", t, n)}; state[d] = door(known[d])
    return n

if __name__ == "__main__":
    rng = random.Random(7); ok = True
    def show(name, good):
        global ok; ok &= bool(good); print(f"   {'holds ' if good else 'BROKEN'} {name}")
    u = lambda d: "none" if d < 1e-9 else f"{d*86400:.0f} s" if d < MIN else f"{d*1440:.0f} min" if d < 2 / 24 else f"{d*24:.0f} h" if d < 2 else f"{d:.0f} days"

    print("1. Tom never gives up, with any number of accounts, devices, computers and changed apps")
    for T, name in ((1, "first day"), (30, "first month"), (365, "first year"), (730, "two years"), (3650, "ten years")):
        ts = stubborn(T); print(f"   {name:12} {len(ts):4} comebacks" + ("   on day " + ", ".join(f"{x:.3g}" for x in ts) if T == 365 else ""))
    year = len(stubborn(365))
    slow = [len(stubborn(365, tap=lambda: rng.expovariate(24))) for _ in range(300)]
    show(f"when V takes an hour on average to notice, {min(slow)} to {max(slow)} in a year", max(slow) <= year)

    print("2. A Tom who works out the best moments")
    a, b = best(365), tries(365); print(f"   all choices, every rounding in his favour: at most {a:.0f} in a year; the best of 200 000 tries: {b}")
    show("waiting cleverly gives him at most one more", b <= year + 1 and a <= year + 1)

    print("3. Paid in time or in computing work? Comebacks in a year")
    print("   paid in time, whatever he has:", year)
    for p in (1, 10, 100, 1000): print(f"   paid in work, and he has {p:5} times a phone: {len(stubborn(365, power=p))}")

    print("4. Honest strangers whom nobody has introduced, in the year of Tom's first comeback")
    print("   Tom comes back    door shut   mean wait   longest wait")
    for k in (0, 1, 2, 3, 4, 5, 99):
        n, c, m, l = honest(k); print(f"   {'never' if not k else 'all year ('+str(n)+')' if k == 99 else str(n)+' times':16} {100*c:6.2f} %   {u(m):10}  {u(l)}")
    print("   Other rules, Tom all year / Tom only once:")
    for name, g in (("one stranger a day", 1.0), ("one stranger a week", 7.0), ("one in 90 days", 90.0)):
        print(f"   {name:24} {int(365/g)+1:4} comebacks, mean wait {u(g/2):8} / the same      law: {law(int(365/g)+1,365):5.1f} days")
    for c in (7.0, 30.0, CAP, 90.0):
        n, _, m, _ = honest(99, cap=c); print(f"   this door, up to {c:3.0f} days {n:4} comebacks, mean wait {u(m):8} / {u(honest(1,cap=c)[2]):8}      law: {law(n,365):5.1f} days")
        show("nobody can beat the law, and it doesn't either", m >= law(n, 365) * 0.999)

    print("5. How often does V's phone ring for him in that year? V needs an hour on average to see it, and up to 8 at night")
    rings = []
    for s in range(2000):
        r = random.Random(s); t = r.random(); w = 0.0; last = -1e9; k = 0
        while t < 365:
            d = r.expovariate(24) + (max(0.0, 8 / 24 - t % 1) if t % 1 < 8 / 24 else 0)
            g = gap(faded(w, t - last)); k += (1 + int(d / g)) if g else 5 + min(15, 5 * int(d * 24))   # a quiet door: 5 an hour, 20 a day
            t += d; w = raised(w, t - last); last = t; t += w
        rings.append(k)
    print(f"   Tom with a thousand accounts at the door: {np.mean(rings):.0f} new people in a year on average, {max(rings)} at most, {year} blocks")

    print("6. V's devices")
    good = True
    for s in range(3000):
        r = random.Random(s); ops = []; t = 0
        for a in range(r.randrange(1, 12)):
            t += r.expovariate(0.3); ops.append(("in", t, a))
            if r.random() < .6: ops.append(("tom", t + r.random() * 5, a))
            if r.random() < .1: ops.append(("heard", t + r.random(), a))
        x = door(ops); r.shuffle(ops); good &= door(ops) == x and door(ops + ops[:3]) == x
    show("the same door on every device, in whatever order the ops came, also twice", good)
    w, _ = door([("in", i * MIN, i) for i in range(20)] + [("tom", 1 + i * MIN, i) for i in range(20)])
    show(f"20 accounts let in beforehand and blocked one by one are one comeback (wait {w*1440:.0f} min)", abs(w - FIRST) < 1e-9)
    for on, name in (((0.95, 0.4), "phone nearly always on, PC 40 %"), ((0.5, 0.5), "both on half of the time, by chance")):
        x = [two_devices(s, on) for s in range(12)]; print(f"   {name}: {np.mean(x):.1f} comebacks a year on average, {max(x)} at most")

    ops = [("in", 365.0, 1), ("tom", 365.01, 1)]; w, l = door(ops); w2, l2 = door(ops + [("heard", 0.02, 1)])
    show(f"a PC whose clock is a year ahead: shut until day {l2+w2:.2f}, and until day {l+w:.0f} without a note of when it was heard", l2 + w2 <= 0.02 + FIRST + 1e-9)
    print("7. A link that many strangers use, with robots among them that V blocks at once (180 days)")
    for perday, bad in ((2, 0.5), (10, 3), (50, 20)):
        for c in (CAP, OPEN_CAP):
            res = []
            for s in range(6):
                r = random.Random(s); t = 0.0; w = 0.0; last = -1e9; free = 0.0; waits = []
                while t < 180:
                    t += r.expovariate(perday + bad); enter = max(t, free)
                    if r.random() < perday / (perday + bad): waits.append(min(enter, 180) - min(t, 180))
                    elif enter < 180: w = raised(w, enter - last, c); last = enter; free = enter + w
                res.append((np.mean(waits), max(waits)))
            m = np.mean(res, 0); print(f"   {perday:3} honest and {bad:3} robots a day, shut for at most {u(c):7}: mean wait {u(m[0]):8} longest {u(m[1])}")

    print("8. A patient Tom, who lets accounts in quietly and uses them later: comebacks in a year")
    print("   V takes for real people:   no limits   20 places   and V sends back all recent strangers after the second")
    worst = 0
    for q in (0, .05, .2, .5):
        m = lambda pl, sw: max(np.mean([patient(s, q, d, pl, sw) for s in range(8)]) for d in (0, 7, 30))
        a, b, c = m(False, False), m(True, False), m(True, True); worst = max(worst, c)
        print(f"   {100*q:3.0f} % of his accounts {a:17.0f} {b:11.0f} {c:11.0f}")
    show("with both, never more than 30", worst <= 30)
    print("9. Tom's accounts and one honest stranger at the door, one is drawn when it opens")
    print("   " + "; ".join(f"{N} of his: {100/(N+1):.3g} %" for N in (0, 1, 10, 1000)))
    print("\nall hold" if ok else "\nBROKEN"); sys.exit(not ok)
