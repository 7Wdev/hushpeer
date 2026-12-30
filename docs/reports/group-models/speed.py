"""Where the seconds of a hidden group go, and what makes it faster without giving anything away. A model, not hp-sim.
A leg by way of relays: a stamp; the own anchor holds the bundle 0.2-2 s and looks for the tag (0.1-0.5 s with the dial, 0.2-0.4 s for the first answer);
the receiver's relay holds it 0.2-2 s (M2 8.3: every bundle that came from a neighbour), 0.05-0.15 s to the receiver. hand_on.py and hand_on2.py left the second
hold out. An ack is no bundle and isn't held: 0.3-0.8 s (M4 15.27 measured 0.10-0.42 s on one relay). A direct link between contacts: 0.05-0.2 s, no stamp.
   python speed.py [runs]"""
import heapq, random, sys
from multiprocessing import Pool
def one(m, st, wrong, seed, parts=8, wait=5.0, both=False, deg=0, trees=1, linked=.7, share=False, bad=0.0, idle=0.0, served=0.0, liar=False, miss=0.0, again=0.0):
    """m members with 2 devices, a third on. parts: 8, or 0 = by one's own speed. both: the anchor gives the bundle to all relays of the receiver (2 or 3)
    and not to one. deg: contacts that a member has in the group on average, from 2 on: 2 is a tree, where everybody who joined was the contact of one who was in. 0: none. trees: 1, or 2 ways through the group beside each other.
    linked: how many pairs of contacts who are both on have a direct link (some are behind NATs that don't let one through).
    share: a device shares its part with those it has a direct link to, first. bad: so many of the devices that are on take a part and do nothing.
    idle: so many say that they took a part, and do nothing. served: seconds after which a part comes back that nobody said "served" to (0: never; over direct links only).
    liar: those who are idle say "served" as well.
    miss: so many lookups of a tag find nothing (3 of 40 on the real DHT, docs/spikes/dht-punch.md; one PC, one day), by chance and each for itself.
    again: seconds after which the anchor looks once more, up to 3 times in all (0: never)."""
    g = random.Random(seed); n = 2 * m; on = [True] + [g.random() < 1 / 3 for _ in range(n - 1)]
    bel = [o if g.random() >= wrong else not o for o in on]; U = g.uniform
    nb = [[] for _ in range(n)]
    if deg:
        p = max(0, deg - 2) / (m - 1); con = [[False] * m for _ in range(m)]
        for a in range(m):
            for b in range(a): con[a][b] = con[b][a] = g.random() < p
        for a in range(1, m):                                              # whoever joined was the contact of somebody who was in
            b = g.randrange(a); con[a][b] = con[b][a] = True
        for i in range(n):
            for j in range(i):
                if on[i] and on[j] and (i // 2 == j // 2 or con[i // 2][j // 2] and g.random() < linked): nb[i].append(j); nb[j].append(i)
    ev, seq = [], 0; got = {0: 0.0}; busy = [0.0] * n; cost = [0] * n; acked = set(); lazy = [i > 0 and g.random() < bad for i in range(n)]; slow = [set() for _ in range(n)]; idler = [i > 0 and g.random() < idle for i in range(n)]
    def push(t, *x):
        nonlocal seq; seq += 1; heapq.heappush(ev, (t, seq, x))
    def leg():
        relay = lambda: U(.1, .5) + U(.2, 2) + U(.05, .15)
        late = 0.0                                                          # with miss = 0 nothing is drawn, so older runs come out the same
        for _ in range(3 if again else 1):
            if not miss or g.random() >= miss: break
            late += U(1, 3) + again
        else: return None
        return late + U(.2, 2) + U(.2, .4) + (min(relay() for _ in range(g.choice((2, 3)))) if both else relay())
    def send(t, who, to, part, key):
        busy[who] = max(busy[who], t) + st; cost[who] += 1; l = leg()
        if l is not None: push(busy[who] + l, "in", to, part, key, None)
        return busy[who]
    def hand(t, who, part, frm=None):
        """part: (believed on, believed off), without who. Those believed on come first, everywhere."""
        a, b = part
        if share and nb[who]:                                              # those with a link have it that way
            l = set(nb[who]); a = [d for d in a if d not in l]; b = [d for d in b if d not in l]
        k = len(a) + len(b)
        if not k: return
        q = [j for j in nb[who] if j != frm and j not in slow[who]] if share and k * st > .3 else []
        if q:
            g.shuffle(q); q = q[:max(1, round(k * st / .3))]; f = len(q) + 1
            for i, j in enumerate(q):
                p = (a[i * len(a) // f:(i + 1) * len(a) // f], b[i * len(b) // f:(i + 1) * len(b) // f]); push(t + U(.05, .2), "in", j, p, None, who)
                if idler[j] and served and not liar: slow[who].add(j); push(t + served, "back", who, p)
                if lazy[j]: slow[who].add(j); push(t + 1.0, "back", who, p)   # it says "taken" over the link, or the part comes back after 1 s
            i = f - 1; a = a[i * len(a) // f:]; b = b[i * len(b) // f:]; k = len(a) + len(b)
            if not k: return
        f = parts or max(4, min(24, round(1.5 / st)))
        if parts == 0 and k * st <= 2.5: f = k                              # quick enough to serve all of it oneself
        if k <= f or not a:
            for d in a + b: send(t, who, d, ([], []), None)
            return
        f = min(f, len(a))
        for i in range(f): give(t, who, (a[i * len(a) // f:(i + 1) * len(a) // f], b[i * len(b) // f:(i + 1) * len(b) // f]), ())
    def give(t, who, p, tried):
        a, b = p; c = [d for d in a if d not in tried]
        if not c or len(a) + len(b) == 1:
            for d in a + b:
                if d not in tried: send(t, who, d, ([], []), None)
            return
        h = g.choice(c); key = (who, h, seq); e = send(t, who, h, ([d for d in a if d != h], b), key); push(e + wait, "late", who, h, p, tried + (h,), key)
    def start(t):
        for _ in range(trees):
            ds = list(range(1, n)); g.shuffle(ds); hand(t, 0, ([d for d in ds if bel[d]], [d for d in ds if not bel[d]]))
    def links(t, i):
        for j in nb[i]:
            if j not in got: push(t + U(.05, .2), "link", j)
    start(0.0); links(0.0, 0)
    while ev:
        t, _, x = heapq.heappop(ev)
        if x[0] == "link":
            if x[1] not in got: got[x[1]] = t; links(t, x[1])
        elif x[0] == "in":
            _, to, part, key, frm = x
            if not on[to]: continue
            if to not in got: got[to] = t; links(t, to)
            if key and not lazy[to]: push(t + U(.3, .8), "ack", key)
            if not lazy[to] and not idler[to]: hand(t, to, part, frm)
        elif x[0] == "back": hand(t, x[1], x[2])
        elif x[0] == "ack": acked.add(x[1])
        else:
            _, who, h, p, tried, key = x
            if key not in acked: give(t, who, p, tried)
    live = sum(on) - 1; ts = sorted(v for d, v in got.items() if d); q = lambda p: ts[min(len(ts), max(1, -int(-p * live // 1))) - 1] if ts else 0.0
    return q(.5), q(.95), cost[0], sum(cost) / n, max(cost), live - len(ts)
def job(a):
    kw, runs = a; r = [one(seed=s, **kw) for s in range(runs)]; m = [sorted(x[i] for x in r) for i in range(6)]
    return m[0][runs // 2], m[1][runs // 2], m[1][int(runs * .95)], m[2][runs // 2], sum(m[3]) / runs, m[4][runs // 2], sum(m[5])
PARTS = lambda st: 24 if st < .1 else 8
WAYS = [("version 2, corrected", dict(wait=5.)), ("tuned", "T"), ("tuned, 2 ways", dict(trees=2)), ("links, 2 contacts", dict(deg=2)), ("links, 4 contacts", dict(deg=4)),
        ("sharing, no contacts", dict(share=True)), ("sharing, 2 contacts", dict(deg=2, share=True)), ("sharing, 4 contacts", dict(deg=4, share=True)), ("sharing, 7 contacts", dict(deg=7, share=True)),
        ("version 2, 1 in 10 lazy", dict(bad=.1)), ("sharing, 4, 1 in 10 lazy", dict(deg=4, share=True, bad=.1))]
def kws(m, st, w, kw):
    if kw == WAYS[0][1] or kw == dict(bad=.1): return dict(m=m, st=st, wrong=w, wait=5., parts=8 if 2 * m > 24 else 10**9, bad=kw.get("bad", 0))
    return dict(m=m, st=st, wrong=w, both=True, wait=4.5, parts=PARTS(st) if 2 * m > 24 else 10**9, **({} if kw == "T" else kw))
if __name__ == "__main__":
    runs = int(sys.argv[1]) if len(sys.argv) > 1 else 200; jobs = [(m, name, w, way, (kws(m, st, w, kw), runs)) for m in (5, 30, 250) for name, st in (("S24", .07), ("2018 slow", .385)) for w in (.1, .3) for way, kw in WAYS]
    with Pool(4) as p:
        for (m, name, w, way, a), r in zip(jobs, p.imap(job, [j[4] for j in jobs])):
            print(f"{m:4} {name:9} wrong {w:.0%} {way:24} half {r[0]:5.1f}  95% {r[1]:5.1f} s (p95 of runs {r[2]:5.1f}) | stamps sender {r[3]:3} each {r[4]:.2f} most {r[5]:3} missed {r[6]}")
