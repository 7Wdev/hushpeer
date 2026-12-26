# A model of the alibi (docs/spec/blocking-draft.md, section 4) and attacks on it, orch's (8106700190) too. Lists count only if: the lister is not blocked, the list came at least
# GAP months before the block, and the lister is known here for longer than the blocked one, or was verified in person.
import os, hashlib, random
H=lambda *p: hashlib.blake2s(b''.join(p),digest_size=12).digest(); new=lambda: os.urandom(32); random.seed(6); GAP=1
class P:                       # somebody who sends lists
    def __init__(s): s.id=new(); s.todo=[]; s.r={}
    def add(s,x): s.r[x]=os.urandom(16); s.todo.append(x); return s.r[x]
    def month(s): now,s.todo=s.todo[:24],s.todo[24:]; l=[H(x,s.r[x]) for x in now]+[os.urandom(12) for _ in range(24-len(now))]; random.shuffle(l); return l
class V:
    def __init__(s): s.lists=[]; s.since={}; s.ver=set(); s.blocked={}
    def meet(s,p,m,verified=False): s.since[p.id]=m; verified and s.ver.add(p.id)
    def got(s,p,m): s.lists.append((p.id,m,set(p.month())))
    def block(s,p,m): s.blocked[p.id]=(m,s.since[p.id])
    def alibi(s,x,rs,strict):
        m,met=max(s.blocked.values())
        for who,lm,l in s.lists:
            if any(H(x,r) in l for r in rs):
                if not strict and lm<m: return True
                if strict and lm<=m-GAP and who not in s.blocked and (who in s.ver or s.since[who]<met): return True
        return False
def world():
    v=V(); old,late,b,b2,b3=P(),P(),P(),P(),P()
    v.meet(old,0); v.meet(b,3); v.meet(b2,4); v.meet(b3,4); v.meet(late,5)
    x={k:new() for k in ("innocent","fresh","spare_b","spare_b2","spare_b2b3","quarrel","honest_before","late_friend")}; r={}
    r["innocent"]=[old.add(x["innocent"])]; r["spare_b"]=[b.add(x["spare_b"])]; r["spare_b2"]=[b2.add(x["spare_b2"])]
    r["spare_b2b3"]=[b2.add(x["spare_b2b3"]),b3.add(x["spare_b2b3"])]; r["honest_before"]=[old.add(x["honest_before"])]; r["late_friend"]=[late.add(x["late_friend"])]
    for m in range(5,12): [v.got(p,m) for p in (old,late,b,b2,b3)]
    r["quarrel"]=[old.add(x["quarrel"])]; [v.got(p,12) for p in (old,late,b,b2,b3)]     # added while they already quarrel
    v.block(b,12); r["fresh"]=[old.add(x["fresh"])]; [v.got(p,13) for p in (old,late,b2,b3)]
    return v,x,r
v,x,r=world()
t={"innocent":"innocent, an old friend knows them","late_friend":"innocent, only a newer friend knows them","fresh":"new account after the block","spare_b":"spare account, listed by the blocked one (orch's hole)",
   "spare_b2":"spare account, listed by a second account of theirs","spare_b2b3":"spare account, listed by two more of theirs","quarrel":"account made during the quarrel, added by an old friend","honest_before":"second account an old friend added long before"}
print("first form | with the cures"); [print(f"{'cleared' if v.alibi(x[k],r[k],0) else '-':10} | {'cleared' if v.alibi(x[k],r[k],1) else '-':10} {n}") for k,n in t.items()]
