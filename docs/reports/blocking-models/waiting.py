"""How long do strangers wait at the door for public copies (docs/spec/M5c-blocking.md, 3.4)? Version 18 let them in one by one while the
door remembered, in an order that is drawn, with Tom in the draw. Whoever wasn't drawn before him waited through the next closing as well,
and keys.py, which lets in everybody who waits, didn't show it. This compares five ways. The spec has "20 at once" now, 20 a day.

  python waiting.py          under a minute
Assumed: a Tom who never gives up; V says the word a day after an account of his has shown itself. He always has `places` accounts in
the queue. Those that get in while another one of his is active keep silent and strike when that one is blocked, unless V sweeps them.
"""
import multiprocessing as mp, random, statistics as S
FIRST, MOST, HALF, T = 2 / 24, 60.0, 30.0, 365.0

def year(seed, rate, places, sweep, how):
    r = random.Random(seed); t = 0.0; words = []; waits = []; visits = 0; shut = step = 0.0; active = None; word = None; silent = []; opened = -1.0
    nxt = r.expovariate(rate / T); start = r.expovariate(1 / 30); q = [];                             # q: (since when, is it Tom, openings seen)
    INF = 1e18
    def strike(c, t): return c, t + 1.0
    while True:
        if t >= start:
            have = sum(1 for x in q if x[1])
            q += [[t, True, 0] for _ in range(places - have)]
        go = max(t, shut, step) if q else INF
        arr = nxt if nxt <= T else INF
        n = min(go, arr, word if word is not None else INF, start if t < start else INF)
        if n == INF or n > T + 1500 or (n > T and arr == INF and not any(not x[1] for x in q)): break
        t = n
        if word is not None and t == word:                                                           # V blocks the active one
            visits += t <= T; 
            w = min(MOST, max([FIRST] + [(12 if active >= s else 1) * x * .5 ** ((t - s) / HALF) for s, x in words])); words.append((t, w)); shut = max(shut, t + w); step = 0.0
            if sweep: silent = []
            if silent: active, word = strike(silent.pop(0), t)
            else: active = word = None
            continue
        if t == arr: q.append([t, False, 0]); nxt += r.expovariate(rate / T); continue
        if t < start or not q or t < max(shut, step): 
            if t == start: continue
        left = max([x * .5 ** ((t - s) / HALF) for s, x in words], default=0.0); gap = min(1.0, left) if left >= FIRST else 0.0
        if not q: continue
        fresh = shut > opened and bool(words)                                                        # the first moment after a closing
        if fresh: opened = t
        r.shuffle(q)
        if gap == 0 or how == "all at once": now = list(q)
        elif how == "20 at once": now = q[:20]
        elif how == "one by one": now = q[:1]
        elif how == "longest first": now = [min(q, key=lambda x: x[0])]
        else:                                                                                        # "second turn": who has seen an opening before comes in now, and one more
            old = [x for x in q if x[2] >= 1] if fresh else []; rest = [x for x in q if x not in old] if fresh else q
            now = old + rest[:1]
        if fresh:
            for x in q: x[2] += 1
        ids = {id(x) for x in now}; q = [x for x in q if id(x) not in ids]
        for since, tom, _ in now:
            if not tom: waits.append(t - since)
            elif active is None: active, word = strike(t, t)
            elif len(silent) < 20: silent.append(t)
        step = t + max(gap, 1e-3)
    return visits, waits, sum(1 for x in q if not x[1])
def job(a):
    x = [year(s, *a) for s in range(24 if a[1] > 20 else 40)]; w = sorted(y for _, v, _ in x for y in v) or [float('nan')]
    return a, S.mean(n for n, _, _ in x), S.mean(w), w[int(.9 * len(w))], w[-1], sum(z for *_, z in x)
if __name__ == "__main__":
    A = [(rate, p, sw, how) for rate in (5, 30, 195) for p, sw in ((1, True), (5, True), (20, True), (20, False), (200, True)) for how in ("all at once", "20 at once", "one by one", "longest first", "second turn")]
    print("strangers a year | Tom's places | V sweeps | who comes in  | Tom strikes | days they wait | one in ten more than | longest | never got in")
    with mp.Pool(max(1, min(10, mp.cpu_count() - 4))) as p:
        for (rate, pl, sw, how), n, mean, high, most, z in p.imap(job, A): print(f"{rate:16} | {pl:12} | {'yes' if sw else 'no':>8} | {how:13} | {n:11.1f} | {mean:14.1f} | {high:20.0f} | {most:7.0f} | {z:5}", flush=True)
