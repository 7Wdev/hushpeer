"""A record: speed.py has the present numbers. This left out that the receiver's relay holds a bundle, too, and held acks, which aren't.
Way (e) and (f) of the spec's second draft: every bundle and every ack goes by way of the sender's own anchor, which takes one more mix delay
(0.2 to 2 s, evenly), and more of those who are believed to be on aren't (phones that the system has put to sleep). hand_on.py has the rest.
   python hand_on2.py [runs]"""
import random, sys, hand_on as H
from multiprocessing import Pool
class G(random.Random):
    """the model's legs and acks are its only draws from (.3, 1.5) and (.3, .8)"""
    hop = 0
    def uniform(s, a, b): return super().uniform(a, b) + (super().uniform(.2, 2) if s.hop and a == .3 else 0)
def job(a):
    n, f, st, wrong, hop, wait, runs = a; H.WAIT = wait; r = []
    for s in range(runs):
        g = G(s); g.hop = hop; r.append(H.one(n, f, st, 2 / 3, wrong, g))
    m = [sorted(x[i] for x in r) for i in (1, 4, 6)]; return m[0][runs // 2], m[0][int(runs * .95)], m[1][runs // 2], m[2][runs // 2], sum(x[5] for x in r) / runs
if __name__ == "__main__":
    runs = int(sys.argv[1]) if len(sys.argv) > 1 else 200; jobs = []
    for m in (5, 30, 250):
        for name, st in (H.RATES[1], H.RATES[3]):
            for wrong in (.1, .3, .5):
                for hop, wait in ((0, 5.), (1, 5.), (1, 8.)): jobs.append((name, (2 * m - 1, 8 if 2 * m > 24 else 10**9, st, wrong, hop, wait, runs)))
    with Pool(4) as p:
        for (name, a), r in zip(jobs, p.imap(job, [j[1] for j in jobs])):
            print(f"{(a[0]+1)//2:4} members {name:14} belief wrong {a[3]:.0%} {'own anchor' if a[4] else 'direct    '} wait {a[5]:.0f} s | 95 % after {r[0]:5.1f} s (p95 of runs {r[1]:5.1f}) | stamps: sender {r[2]:3} most {r[3]:3} each {r[4]:.2f}")
