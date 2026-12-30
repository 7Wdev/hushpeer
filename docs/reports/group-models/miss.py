"""What if a lookup finds nothing (orch, 8204928714: 3 of 40)?   python miss.py"""
from speed import one, PARTS; from multiprocessing import Pool
def f(a):
    name, m, st, deg, kw = a; r = [one(m=m, st=st, wrong=.1, seed=s, both=True, wait=4.5, parts=PARTS(st) if m > 12 else 10**9, share=True, deg=deg, **kw) for s in range(200)]
    on = (2 * m - 1) / 3; q = lambda i, p: sorted(x[i] for x in r)[int(200 * p)]
    return f"{m:4} members, {deg} contacts, stamp {st:5} s, {name:36} 95% {q(1, .5):5.1f} s (p95 of runs {q(1, .95):5.1f}) | without it, of those on: {sum(x[5] for x in r) / 200 / on:.1%}"
J = [(n, m, st, d, kw) for m in (12, 30, 250) for d in (0, 2, 4) for st in (.07, .385) for n, kw in (("every lookup finds", {}), ("3 of 40 find nothing", dict(miss=.075)), ("the same, looked up again after 5 s", dict(miss=.075, again=5.)))]
if __name__ == "__main__":
    with Pool(4) as p: print("\n".join(p.map(f, J)))
