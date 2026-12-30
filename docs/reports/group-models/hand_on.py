"""Hand-on model: one group message to n devices, none with a direct link. A copy costs one stamp at whoever sends it.
A hander splits its range in f parts and gives each to a device in it that it believes to be on; that one acks at
once. Those believed to be on go first, the others in a second round. No ack in WAIT s: the part goes to the next one. Legs take LEG s (found the anchor, linked, handed over)."""
import heapq, random, sys
WAIT = 5.0
def one(n, f, stamp, off, wrong, g):
    on = [True] + [g.random() >= off for _ in range(n)]
    # who a hander believes to be on: the truth, but for a share "wrong" (both ways)
    bel = [o if g.random() >= wrong else not o for o in on]
    ev, seq = [], 0; got = {0: 0.0}; busy = [0.0] * (n + 1); cost = [0] * (n + 1); acked = set(); tried = {}
    def push(t, *x):
        nonlocal seq; seq += 1; heapq.heappush(ev, (t, seq, x))
    def send(t, frm, to, part, key):
        busy[frm] = max(busy[frm], t) + stamp; cost[frm] += 1
        push(busy[frm] + g.uniform(.3, 1.5), "in", frm, to, part, key)
        return busy[frm]
    def hand(t, who, part):
        """part: devices who still need it, without who"""
        if len(part) <= f: ends = [send(t, who, d, [], None) for d in part]
        else:
            k = len(part); ends = []
            for i in range(f):
                p = part[i * k // f:(i + 1) * k // f]; ends.append(give(t, who, p))
        return max(ends, default=t)
    def give(t, who, p, helpers=()):
        c = [d for d in (helpers or p) if bel[d] and d != who and d not in tried.get(who, ())]
        if not c:                                      # nobody to give it to: all of it by hand
            return max([send(t, who, d, [], None) for d in p])
        h = g.choice(c); rest = [d for d in p if d != h]
        e = send(t, who, h, rest, (who, h)) if rest else send(t, who, h if h in p else p[0], [], None)
        if rest: push(e + WAIT, "late", who, h, p)
        return e
    first = [d for d in range(1, n + 1) if bel[d]]; second = [d for d in range(1, n + 1) if not bel[d]]
    sec = set(second); e = hand(0.0, 0, first)
    if len(second) <= f: hand(e, 0, second)
    else:
        for i in range(f):
            p = second[i * len(second) // f:(i + 1) * len(second) // f]; give(e, 0, p, first or (0,))
    while ev:
        t, _, x = heapq.heappop(ev)
        if x[0] == "in":
            _, frm, to, part, key = x
            if not on[to]: continue
            got.setdefault(to, t)
            if key:
                push(t + g.uniform(.3, .8), "ack", key)
                if part: hand(t, to, part)
        elif x[0] == "ack": acked.add(x[1])
        else:
            _, who, h, p = x
            if (who, h) in acked: continue
            tried.setdefault(who, set()).add(h)
            rest = [d for d in p if d != h]; send(t, who, h, [], None) if h in p else 0; give(t, who, rest, first if p and p[0] in sec else ())
    times = sorted(v for d, v in got.items() if d); live = sum(on) - 1
    q = lambda p: times[min(len(times) - 1, int(p * live))] if times else 0
    return q(.5), q(.95), times[-1] if times else 0, live - len(times), cost[0], sum(cost) / (n + 1), max(cost)
RATES = [("S24, GPU", .005), ("S24, 4 cores", .070), ("2018, fast end", .185), ("2018, slow end", .385)]
if __name__ == "__main__":
    runs = 200
    for n in (31, 374):
        for f in (8,):
            for name, st in RATES:
                for off, wrong in ((0, 0), (.5, .1)):
                    r = [one(n, f, st, off, wrong, random.Random(s)) for s in range(runs)]
                    m = [sorted(x[i] for x in r) for i in range(7)]; a = lambda i: sum(m[i]) / runs
                    print(f"{n:4} f={f:2} {name:15} off {off:3} wrong {wrong:3} | 50% {m[0][runs//2]:5.1f}  95% {m[1][runs//2]:5.1f}  last {m[2][runs//2]:5.1f} s (p95 {m[2][int(runs*.95)]:5.1f}) missed {sum(m[3])} | sender {a(4):6.1f} each {a(5):.2f} most {a(6):.0f}")
