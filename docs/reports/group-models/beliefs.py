"""Way (e) when more devices are believed to be on and aren't (phones that the system has put to sleep)."""
import random, statistics as S, hand_on
for n in (59, 499):
    for wrong in (.1, .3, .5):
        r = [hand_on.one(n, 8, .07, 2 / 3, wrong, random.Random(s)) for s in range(150)]
        t = sorted(x[1] for x in r); print(f"{n+1} devices, a third on, S24, belief wrong for {wrong:.0%}: 95 % after {t[75]:.1f} s, p95 of runs {t[142]:.1f} s; most stamps at one device {S.median(x[6] for x in r):.0f}, at the sender {S.median(x[4] for x in r):.0f}")
