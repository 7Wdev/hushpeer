"""What a relay (or mailbox) that serves two tags sees: do bundles for both come at the same time? In way (e) each member has its own tag."""
import random, statistics as S
def hits(a, b, w):
    j = n = 0; b = sorted(b)
    for t in sorted(a):
        while j < len(b) and b[j] < t - w: j += 1
        n += j < len(b) and b[j] <= t + w
    return n
def day(g, rate, days): return [g.uniform(8 * 3600, 24 * 3600) + d * 86400 for d in range(days) for _ in range(rate)]
g = random.Random(2)
for rate, days in ((5, 1), (20, 1), (20, 7), (200, 1), (1000, 1)):
    W = 20; same, other = [], []
    for _ in range(300):
        m = day(g, rate, days); lag = lambda: g.uniform(1, 15)                # 95 % within 9 to 19 s by the draft
        a, b = [t + lag() for t in m if g.random() < .9], [t + lag() for t in m if g.random() < .9]
        same.append(hits(a, b, W)); other.append(hits(a, day(g, rate, days), W))
    cut = max(other); print(f"{rate:5} messages a day, {days} day(s): both tags within {W} s: same group median {S.median(same):6.0f}, two strange groups median {S.median(other):5.0f}, at most {cut}; pairs of one group above that: {sum(x > cut for x in same) / 300:.0%}")
from collections import Counter
R, n = 2000, 500
sh = []
for s in range(100):
    c = Counter(r for i in range(n) for r in g.sample(range(R), g.choice((2, 3))))
    sh.append(sum(v for v in c.values() if v > 1) / sum(c.values()))
print(f"250 members, 2 devices, 2 000 relays: places at a relay that has another device of the group too: {S.mean(sh):.0%}")
