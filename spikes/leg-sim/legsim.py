"""Final leg-selection rule: slow estimator + damped margin for elective upgrades,
fast escape when the active leg degrades or goes silent, fast return to the leg we escaped from."""
import random, statistics
HZ, DUR = 5, 600
def path(rnd, mean, sigma, loss=0.0, episodes=None):
    x, out = 0.0, []
    for i in range(DUR*HZ):
        x = 0.9*x + rnd.gauss(0, sigma*0.44); m = mean
        if episodes:
            period, length, bad = episodes
            if (i/HZ) % period < length: m = bad
        out.append(None if rnd.random() < loss else max(1.0, m + x))
    return out
class E:
    def __init__(s, a): s.a=a; s.srtt=None; s.jit=0.0; s.loss=0.0; s.silent=0
    def add(s, v):
        la = s.a*0.5
        if v is None: s.loss = (1-la)*s.loss + la; s.silent += 1; return
        s.silent = 0; s.loss *= (1-la)
        if s.srtt is None: s.srtt = v
        else: s.jit = (1-s.a)*s.jit + s.a*abs(v-s.srtt); s.srtt = (1-s.a)*s.srtt + s.a*v
    def delay(s): return (s.srtt or 1e9) + s.jit
    def score(s): return s.delay() + 400*s.loss
def margin(x): return max(0.2*x, 30.0)
def run(A, B, b_from=3.0):
    S = {'A': (E(1/32), E(1/4)), 'B': (E(1/32), E(1/4))}
    active='A'; el=[]; nsw=0; st_el=st_es=st_rt=0; hold=-1; first=None; pref=None; lat=best=0.0; n=0
    for i in range(DUR*HZ):
        t=i/HZ
        for e in S['A']: e.add(A[i])
        if t < b_from: continue
        for e in S['B']: e.add(B[i])
        o = 'B' if active=='A' else 'A'
        (aslow, afast), (cslow, cfast) = S[active], S[o]
        recent = sum(1 for x in el if t-x < 120)
        st_el = st_el+1 if (t >= hold and cslow.score() < aslow.score() - margin(aslow.score())*(2**min(recent,4))) else 0
        degraded = afast.silent >= 2 or afast.delay() > 1.5*aslow.delay() + 30
        st_es = st_es+1 if (degraded and cfast.silent == 0 and (afast.silent >= 2 or cfast.delay() < afast.delay() - margin(afast.delay()))) else 0
        st_rt = st_rt+1 if (pref == o and t >= hold and cfast.silent == 0 and cfast.score() < afast.score() - margin(afast.score())) else 0
        if st_es >= 2:   active, pref = o, active; nsw+=1; hold=t+3;  st_el=st_es=st_rt=0
        elif st_rt >= 3*HZ: active, pref = o, None; nsw+=1; hold=t+3; st_el=st_es=st_rt=0
        elif st_el >= 2*HZ:
            active, pref = o, None; nsw+=1; el.append(t); hold=t+10; st_el=st_es=st_rt=0
            if first is None: first=t-b_from
        ra = A[i] or 400; rb = B[i] or 400
        lat += ra if active=='A' else rb; best += min(ra, rb); n += 1
    return nsw, first, lat/n, best/n
scen = {
 "relay 120 -> direct 40 appears at 3s": lambda r: (path(r,120,15), path(r,40,8)),
 "120 vs 110 (inside margin)": lambda r: (path(r,120,15), path(r,110,15)),
 "120 vs 92 (borderline)": lambda r: (path(r,120,15), path(r,92,15)),
 "two equal noisy paths 80/80": lambda r: (path(r,80,20), path(r,80,20)),
 "direct 60 with 20s congestion (250) every 2min": lambda r: (path(r,120,15), path(r,60,10,episodes=(120,20,250))),
 "direct 40 with 8% loss vs relay 120 clean": lambda r: (path(r,120,15), path(r,40,8,loss=0.08)),
 "direct 40 dies for 15s every 3min": lambda r: (path(r,120,15), [None if (i/HZ)%180<15 and i/HZ>20 else v for i,v in enumerate(path(r,40,8))]),
}
print(f"{'scenario':<48} {'switches/10min':>15} {'first upgrade':>14} {'avg ms':>7} {'oracle ms':>10}")
for name, mk in scen.items():
    res = []
    for seed in range(200):
        r = random.Random(seed); A,B = mk(r); res.append(run(A,B))
    f = [x[1] for x in res if x[1] is not None]
    print(f"{name:<48} {statistics.mean(x[0] for x in res):>15.1f} {(f'{statistics.median(f):.1f} s' if f else 'never'):>14} {statistics.mean(x[2] for x in res):>7.1f} {statistics.mean(x[3] for x in res):>10.1f}")
