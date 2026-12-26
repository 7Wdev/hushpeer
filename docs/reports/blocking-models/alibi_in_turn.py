# Third form: entry = H(account ‖ r ‖ month), r constant for a pair, new contacts first, then the others in turn. Nobody can tell a repeat.
import os, hashlib, random, time
H=lambda *p: hashlib.blake2s(b''.join(p),digest_size=12).digest(); new=lambda: os.urandom(32); random.seed(8); GAP=1; mb=lambda m: m.to_bytes(4,'big')
class P:
    def __init__(s): s.id=new(); s.fresh=[]; s.turn=[]; s.r={}
    def add(s,x): s.r[x]=os.urandom(16); s.fresh.append(x); return s.r[x]
    def month(s,m):
        t=s.fresh[:24]; s.fresh=s.fresh[24:]; k=min(24-len(t),len(s.turn)); old,s.turn=s.turn[:k],s.turn[k:]; s.turn+=old+t
        l=[H(x,s.r[x],mb(m)) for x in t+old]; l+=[os.urandom(12) for _ in range(24-len(l))]; random.shuffle(l); return l
def alibi(lists,since,ver,blocked,x,rs):                # lists: (who, month received, entries)
    m,met=blocked[1],blocked[2]
    return any(lm<=m-GAP and who!=blocked[0] and (who in ver or since[who]<met) and any(H(x,r,mb(lm)) in l for r in rs) for who,lm,l in lists)
c=P(); inn=new(); r=c.add(inn); crowd=[new() for _ in range(200)]; [c.add(x) for x in crowd]; sent={m:c.month(m) for m in range(1,40)}
def view(first): return [(c.id,m,set(l)) for m,l in sent.items() if m>=first]
B=new(); b=lambda met,m:(B,m,met)
print("V knew C from the start:                    ",alibi(view(1),{c.id:0},set(),b(3,30),inn,[r]))
print("V met C in month 15, 14 after the innocent: ",alibi(view(15),{c.id:15},set(),b(17,30),inn,[r]))
print("... and the block comes 4 months later:     ",alibi(view(15),{c.id:15},set(),b(16,19),inn,[r]),"(their turn has not come yet: they wait)")
f=new(); rf=c.add(f); s40=c.month(40); print("new account, added after the block:         ",alibi(view(1)+[(c.id,40,set(s40))],{c.id:0},set(),b(3,39),f,[rf]))
print("entries that V sees twice in 39 lists:       ",39*24-len(set(e for l in sent.values() for e in l)))
n=[max(next(i for i in range(1,40) if H(x,c.r[x],mb(i)) in sent[i]) for x in crowd)]; print("201 contacts: the last one is listed first in month",n[0])
L=[(m,set(sent[1+m%39])) for m in range(12000)]; toks=[os.urandom(16) for _ in range(48)]; t=time.time(); sum(H(inn,k,mb(m)) in l for k in toks for m,l in L); print(f"check of 48 tokens against 12000 lists: {len(L)*48} hashes; at 0.15 us each {len(L)*48*.15e-6:.2f} s")
