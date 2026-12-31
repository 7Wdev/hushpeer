"""Version 13's door in the life of somebody whom no Tom pesters. Strangers come by the link; V blocks a share of
them some days later, for ordinary reasons. By the draft's rules: whoever waits is drawn at random; while the door
remembers they come in one by one, gap(w) apart; a block of somebody who came in after the last rise is a rise."""
import heapq, random, statistics as S, sys
from turnstile import *
def life(rng, perweek, share, T=1095.0, marked=1.0, notice=3.0):
    """marked: the part of V's blocks that count at the door (1 = every block, as in the draft)."""
    ev = []; t = 0.0
    while (t := t + rng.expovariate(perweek / 7)) < T: heapq.heappush(ev, (t, 0, t))
    w, last, free, wait, out, rises, shut, blocks = 0.0, -1e9, 0.0, [], [], 0, [], 0
    def enter(now, came):
        out.append((came, now - came))
        if rng.random() < share: heapq.heappush(ev, (now + rng.expovariate(1 / notice), 1, now))
    while ev:
        now, kind, x = heapq.heappop(ev)
        if now > T: break
        if kind == 0: wait.append(x)
        elif kind == 1:
            blocks += 1
            if x >= last and rng.random() < marked:
                w = raised(w, now - last); last = now; rises += 1; shut.append((now, now + w)); heapq.heappush(ev, (now + w, 2, 0))
        # who may come in now?
        while wait and now >= last + w - 1e-9:
            g = gap(faded(w, now - last)) if last > -1e8 else 0.0
            if now < free - 1e-9: heapq.heappush(ev, (free, 2, 0)); break
            enter(now, wait.pop(rng.randrange(len(wait)))); free = now + g
    a, z = 365.0, T
    s = sum(max(0, min(z, e) - max(a, b)) for b, e in shut) / (z - a)
    waits = [d for c, d in out if c >= a] + [T - c for c in wait if c >= a]        # still outside at the end: so long at least
    return s, S.mean(waits) if waits else 0, S.quantiles(waits, n=10)[-1] if len(waits) > 9 else max(waits, default=0), blocks / T * 365, rises / T * 365
if __name__ == "__main__":
    for m, name in ((1.0, "every block of a stranger counts, as in the draft"), (0.1, "one block in ten counts: V says that this one keeps coming back")):
        print(name)
        for perweek, share in ((.5, .1), (1, .05), (1, .1), (2, .1), (3, .2), (7, .02), (7, .1)):
            r = [life(random.Random(s), perweek, share, marked=m) for s in range(200)]; q = [S.mean(x[i] for x in r) for i in range(5)]
            print(f"  {perweek:3} strangers a week, V blocks {share:3.0%} ({q[3]:4.1f} a year, {q[4]:3.1f} rises): shut {q[0]:4.0%} of the time, a stranger waits {q[1]:5.1f} days, one in ten more than {q[2]:3.0f}")
