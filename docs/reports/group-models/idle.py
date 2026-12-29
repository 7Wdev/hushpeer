"""Members who take a part and do nothing (spec 1.2, 1.5 rule 2).   python idle.py"""
from speed import one,PARTS; from multiprocessing import Pool
def f(a):
    name,m,st,kw=a; r=[one(m=m,st=st,wrong=.1,seed=s,both=True,wait=4.5,parts=PARTS(st),**kw) for s in range(200)]
    on=(2*m-1)/3; q=lambda i,p: sorted(x[i] for x in r)[int(200*p)]
    return f"{m:4} {st:5} {name:44} half {q(0,.5):5.1f} 95% {q(1,.5):5.1f} (p95 {q(1,.95):5.1f}) | without it, of those on: mean {sum(x[5] for x in r)/200/on:.1%}, worst run in 20 {q(5,.95)/on:.0%}"
J=[(n,m,st,kw) for m in (30,250) for st in (.07,.385) for n,kw in (("nobody idle, 4 contacts",dict(deg=4,share=True)),("1 in 20 idle, no cure",dict(deg=4,share=True,idle=.05)),("1 in 20 idle, 'served' within 15 s",dict(deg=4,share=True,idle=.05,served=15.)),("1 in 20 idle and lying about it",dict(deg=4,share=True,idle=.05,served=15.,liar=True)),
 ("1 in 5 idle, no cure",dict(deg=4,share=True,idle=.2)),("1 in 5 idle, 'served'",dict(deg=4,share=True,idle=.2,served=15.)),("1 in 5 idle, 2 contacts, 'served'",dict(deg=2,share=True,idle=.2,served=15.)),("1 in 20 idle, version 2 by relays only",dict(idle=.05)))]
if __name__=="__main__":
    with Pool(4) as p: print("\n".join(p.map(f,J)))
