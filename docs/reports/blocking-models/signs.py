# How often do two signs of a comeback (docs/spec/blocking-draft.md, section 5) meet by chance? Made-up circles of friends: 2000 people,
# each in 1 to 3 circles of 12 to 40, plus a few loose ties. Months run from 0 to 60, the block is in month 60.
import random, bisect
random.seed(11); N,NOW=2000,60
names=[1/(k+3) for k in range(400)]; cum=[]; t=0
for w in names: t+=w; cum.append(t)
name=[bisect.bisect(cum,random.random()*t) for _ in range(N)]
since=[{} for _ in range(N)]
def tie(a,b):
    if a!=b and b not in since[a]: since[a][b]=since[b][a]=random.randrange(NOW)
pool=[i for i in range(N) for _ in range(random.choice((1,1,2,2,3)))]; random.shuffle(pool)
while pool:
    k=random.randint(12,40); c=set(pool[:k]); pool=pool[k:]
    for a in c:
        for b in c:
            if a<b and random.random()<.45: tie(a,b)
for a in range(N):
    for _ in range(4): tie(a,random.randrange(N))
def alibi(v,b,p,common):                    # a friend c known to v for longer than b, on whose list p stood 1 month before the block or more, while v got the lists
    for c in common:
        if since[v][c]<since[v][b] and since[v][c]<NOW-1:
            start=max(since[v][c],since[p][c]); turn=max(1,-(-len(since[c])//24))
            if start+(0 if since[p][c]>=since[v][c] else random.randrange(turn))+1<=NOW-1: return True
    return False
def trial(kind,similar,again,readd):
    v=random.randrange(N)
    if len(since[v])<5: return None
    b=random.choice(list(since[v])); mb=[c for c in since[v] if c in since[b]]
    if kind=="innocent":
        cand=[p for c in random.sample(list(since[v]),min(5,len(since[v]))) for p in since[c] if p!=v and p not in since[v]]
        if not cand: return None
        p=random.choice(cand); mp=[c for c in since[v] if c in since[p]]; same=name[p]==name[b]; ali=alibi(v,b,p,mp)
    else: mp=[c for c in mb if random.random()<readd]; same=random.random()<similar; ali=False
    s=[bool(mp and mb) and random.choice(mp)==random.choice(mb), same, len(mp)>=2 and 2*len(set(mp)&set(mb))>=len(mp), random.random()<again]
    return sum(s),ali
def run(n,*a): r=[x for x in (trial(*a) for _ in range(n)) if x]; return r
inn=run(30000,"innocent",0,.1,0); z=len(inn); deg=sum(map(len,since))/N
two=sum(s>=2 for s,_ in inn)/z; left=sum(s>=2 and not a for s,a in inn)/z
print(f"contacts per person {deg:.0f}; innocent friends of friends: {two:.1%} show two signs, {sum(a for _,a in inn)/z:.0%} have an alibi, so {left:.1%} would wait (1 in {1/left:.0f})")
print(f"without the alibi 1 in {1/two:.0f}")
for t,sim,again,re in (("careless: same name mostly, comes back to the same friends",.8,.5,.5),("half careful",.3,.5,.3),("careful: new name, one or two friends",0.02,.3,.1),("a new name and no friends: a stranger",0.02,.5,0)):
    r=run(8000,"back",sim,again,re); print(f"back again, {t:58} {sum(s>=2 for s,_ in r)/len(r):4.0%} wait")
