# Made-up people, second form. A run = the messages of one hour. Known per contact: when runs came and whether they were answered.
import random, statistics as st, sys
WARM,DAYS,N=60,365,60
def simulate(seed,rules,pest=None):
    R=random.Random(seed); T=WARM+DAYS; asks={k:0 for k in rules}; muted={k:set() for k in rules}; hit={k:None for k in rules}
    away=set(d for s in (R.randrange(WARM,T-10),R.randrange(WARM,T-10)) for d in range(s,s+10))
    who=[[min(6,R.lognormvariate(-1.2,1.2)),R.choice((.9,.8,.6,.3,.08)),set(R.sample(range(T),6)),0] for _ in range(N)]
    for i in range(0,N,10): who[i][3]=R.randrange(WARM,T)             # one in ten is new during the year
    if pest: who[1]=[pest[0],pest[1],set(),0]
    runs=[[] for _ in who]                                            # [day, answered by then or later, answered itself]
    for d in range(T):
        act=0
        for i,(lam,p,busy,start) in enumerate(who):
            if d<start: continue
            if pest and i==1 and d>=WARM+30: lam,p=pest[2],0
            for _ in range(sum(R.random()<lam/12 for _ in range(12))+(4 if d in busy else 0)):
                a=d not in away and R.random()<p; act+=a
                if a:
                    for x in runs[i][-30:]: x[1]=True                 # an answer answers what came before
                runs[i].append([d,a,a])
        if d<WARM: continue
        for i in range(N):
            last=next((j for j in range(len(runs[i])-1,-1,-1) if runs[i][j][1]),-1); open_=[x[0] for x in runs[i][last+1:] if d-x[0]<7]
            if len(open_)<10 or len(set(open_))<3: continue
            old=runs[i][:last+1][-60:]; share=sum(x[2] for x in old)/len(old) if len(old)>=20 else 0   # of those before the silence, how many got an answer
            weeks=[sum(1 for x in runs[i] if d-7*(w+1)-6<=x[0]<=d-7*(w+1)+0) for w in range(8)]
            for name,rule in rules.items():
                if i in muted[name] or (hit[name] is not None and i==1 and pest): continue
                if rule(len(open_),share,st.median(weeks),act):
                    if pest and i==1: hit[name]=d-(WARM+30)+1 if d>=WARM+30 else -1
                    else: asks[name]+=1; muted[name].add(i)
    return asks,hit
rules={
 "A  10 open in a week":                     lambda n,share,wk,act: True,
 "B  A, and you are answering others":       lambda n,share,wk,act: act>=1,
 "C  B, and 3x their usual week":            lambda n,share,wk,act: act>=1 and n>=3*max(wk,2),
 "D  C, or you mostly answered and stopped": lambda n,share,wk,act: act>=1 and (n>=3*max(wk,2) or (share>=.6 and n>=20)),
}
U=24
tot=[simulate(s,rules)[0] for s in range(U)]
for k in rules: v=[x[k] for x in tot]; print(f"{k:44} harmless people asked about per user and year: mean {st.mean(v):5.2f}, worst of {U} users {max(v)}")
for nm,p in (("wrote 1 a day, now 5 a day, no answer",(1,.8,5)),("wrote 5 a day, still 5 a day, but you stopped answering",(5,.8,5)),("wrote rarely, now 12 a day",(.2,.5,12))):
    h=[simulate(100+s,rules,p)[1] for s in range(12)]
    print(f"\n{nm}:"); [print(f"   {k:44} found {sum(x[k] is not None and x[k]>0 for x in h)}/12, median day {st.median([x[k] for x in h if x[k] and x[k]>0] or [0]):.0f}") for k in rules]
