"""Point 1 of the brief: the ways a group message takes over the internet. A model, not hp-sim: no router, no loss, no queues at relays.
Measured in docs/spikes/dht-punch.md: a lookup's first answer 0.23 s (p95 0.33), its end 2.53 s (p95 10.66). Assumed: dial and relay hello
0.1-0.5 s, push 0.05-0.15 s, 6 KB for a new link both ways, 1 KB for a frame with the bundle, 16 dials at a time, 2 devices per member,
2 or 3 anchors for each device, drawn evenly from R relays, a third of the devices on."""
import math, random, statistics as S, sys
from collections import Counter
import hand_on
LINK, FRAME, DEV = 6.0, 1.0, 2
def logn(g, med, p95): return med * math.exp(g.gauss(0, 1) * math.log(p95 / med) / 1.645)
first = lambda g: logn(g, .23, .33); end = lambda g: logn(g, 2.53, 10.66)
dial = lambda g: g.uniform(.1, .5); push = lambda g: g.uniform(.05, .15)
def q95(ts, live): return sorted(ts)[max(0, math.ceil(.95 * live) - 1)] if len(ts) >= math.ceil(.95 * live) else float("inf")
def world(m, R, g):
    n = m * DEV; on = [True] + [g.random() < 1 / 3 for _ in range(n - 1)]
    return n, on, [g.sample(range(R), min(R, g.choice((2, 3)))) for _ in range(n)]
def fan(g, relays, t0):
    slots = [t0] * 16; out = {}
    for r in relays:
        i = min(range(16), key=lambda i: slots[i]); slots[i] += dial(g); out[r] = slots[i] + push(g)
    return out
def run(way, m, R, st, g):
    n, on, anc = world(m, R, g); live = sum(on) - 1
    rel = Counter(r for i in range(n) if on[i] for r in anc[i]); allr = list({r for i in range(n) for r in anc[i]}); g.shuffle(allr)
    if live < 1: return None
    if way == "a":
        at = fan(g, allr, st + end(g)); ts = [min(at[r] for r in anc[i]) + push(g) for i in range(1, n) if on[i]]
        return q95(ts, live), len(allr) * (LINK + FRAME), (LINK + FRAME) + FRAME * max(rel.values()), max(rel.values())
    if way == "b":
        t = st + first(g) + dial(g) + push(g); found = [r for r in allr if g.random() < .9]; at = fan(g, found, t + end(g)); at[allr[0]] = t
        ts = [min((at[r] for r in anc[i] if r in at), default=float("inf")) + push(g) for i in range(1, n) if on[i]]
        return q95([t for t in ts if t < 1e9], live), LINK + FRAME, len(found) * (LINK + FRAME), max(rel.values())
    if way == "c":
        ts = [st + push(g) + push(g) for i in range(1, n) if on[i]]; return q95(ts, live), 3 * FRAME, FRAME * (live + 1), n
    if way == "d":                                                      # contacts in the group: 4 on average, links of those who are on; anchors with several members
        deg = 4 / (n / DEV) ; nb = {i: set() for i in range(n)}
        for i in range(n):
            for j in range(i):
                if on[i] and on[j] and (i // DEV == j // DEV or g.random() < min(1, deg)): nb[i].add(j); nb[j].add(i)
        by = {}
        for i in range(n):
            if on[i]:
                for r in anc[i]: by.setdefault(r, []).append(i)
        got = {0: st}; todo = [0]; load = Counter()
        while todo:
            i = min(todo, key=got.get); todo.remove(i)
            for j in list(nb[i]) + [k for r in anc[i] for k in by[r]]:
                t = got[i] + push(g) + (push(g) if j not in nb[i] else 0)
                if j != i and t < got.get(j, 1e9): got[j] = t; todo.append(j)
        ts = [t for i, t in got.items() if i]; return q95(ts, live), FRAME * (len(nb[0]) + len(anc[0])), FRAME * max(rel.values()), max(rel.values()), len(ts) / live
    f = 10**9 if way == "f" else 8                                       # e: a tag for each, handed on in parts; f: the same, by the sender alone
    r = hand_on.one(n - 1, f, st, 2 / 3, .1, g); return r[1], r[4] * (LINK + FRAME), LINK + 2 * FRAME, 1, r[5], r[6]
if __name__ == "__main__":
    for R in (50, 2000):
        for m in (5, 30, 250):
            for way in "abcdef":
                for name, st in hand_on.RATES[1:] if way in "ef" else [("", .07)]:
                    if way in "ef" and name.startswith("2018, fast"): continue
                    rs = [x for s in range(200) if (x := run(way, m, R, st, random.Random(s * 7 + m)))]
                    c = lambda i: S.median(x[i] for x in rs); t = sorted(x[0] for x in rs)
                    miss = sum(x[0] == float("inf") for x in rs)
                    extra = f" stamps each {c(4):.2f}, most {c(5):.0f}" if way in "ef" else f" reached {S.mean(x[4] for x in rs):.0%}" if way == "d" else ""
                    print(f"R={R:4} members {m:3} ({way}) {name:14} 95% at {t[len(t)//2]:5.1f} s (p95 of runs {t[int(len(t)*.95)]:5.1f}), not reached 95% in {miss:3}/200 | sender {c(1):7.0f} KB, busiest relay {c(2):6.0f} KB, most members seen by one relay {c(3):.0f}{extra}")
