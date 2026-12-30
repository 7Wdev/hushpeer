"""Attacks on the transfers of 6.3, with the rules of reigns.py.   python transfers.py two|pair|self|again FIRST RUNS
   two: one account accepts two offers on two devices.  pair: two owners of before slip in a second offer.  self: withdrawals.  again: honest groups that
   change hands 1 to 9 times; who owns them and who is muted is known without the rules."""
import sys
import random, reigns as R
mode,first,N=sys.argv[1],int(sys.argv[2]),int(sys.argv[3])
base=R.rnd_op
if mode=='pair':      # two owners of before slip a second offer in
    R.KINDS=["add"]*3+["remove"]*4+["role"]*3+["offer"]*8+["accept"]*14+["mute","leave","devices"]
    tried=bad=0; ex=[]
    for s in range(first,first+N):
        ops,seen=R.rnd(s,9); L=R.Log(ops,seen); g=random.Random(s)
        if len(L.reigns)<3: continue
        for i in range(len(L.reigns)-2):
            O,D=L.reigns[i][0],L.reigns[i+1][0]; tips=sorted((o for o in ops if L.sees(o,i) and not L.sees(o,i+1)),key=lambda o:o.id)
            for _ in range(10):
                if not tips: break
                p=g.choice(tips); x=R.Op(O,1,g.choice(["remove","role","add"]),g.choice([a for a in "OABCD" if a!=O]),None,[p])
                if x.kind=="role": x.v=g.choice([R.ADMIN,R.MEMBER])
                t=R.Op(O,2,"offer",D,None,[x]); a=R.Op(D,2,"accept",t,None,[t]); tried+=1
                order=[a]+seen if g.random()<.5 and a.anc.isdisjoint(seen) else seen+[a]
                A=R.Log(ops|{x},seen); B=R.Log(ops|{x,t,a},order)
                if B.reigns==A.reigns and A.state()!=B.state(): bad+=1; ex.append(s)
    print('pairs tried',tried,'changed something',bad,ex[:4])
if mode=='self':      # offers to oneself among the others
    R.KINDS=["add"]*3+["remove"]*4+["role"]*3+["offer"]*8+["accept"]*14+["mute","leave","devices"]
    def ro(g,acc,view,who,dev,kind=None):
        o=base(g,acc,view,who,dev,kind)
        if o and o.kind=="offer" and g.random()<.4: o.t=who
        return o
    R.rnd_op=ro; one=bad=o_same=o_two=o_bad=wd=wdbad=0
    for s in range(first,first+N):
        ops,seen=R.rnd(s,8); L=R.Log(ops,seen); st=L.state(); g=random.Random(s); acc=sorted((o for o in ops if o.kind=="accept"),key=lambda o:o.id)
        if sum(o.kind not in R.FREE for o in ops)<=9:
            sol=L.solutions(); one+=1; bad+= len(sol)!=1 or sol[0]!=L.st
        two=len({a.t for a in acc if a.by==a.t.by})>1
        for _ in range(6):
            o2=acc[:]; g.shuffle(o2); q=[]
            while o2: a=next(x for x in o2 if not any(y in x.anc for y in o2)); o2.remove(a); q.append(a)
            M=R.Log(ops,q)
            if M.reigns==L.reigns:
                o_same+=1
                if M.state()!=st: o_two+=two; o_bad+=not two
        # a withdrawn offer, accepted late, by its target alone
        for i,x in enumerate(L.starts):
            if i and x and L.reigns[i][0]==L.reigns[i][1]:
                w=next(iter(x)).t
                for t in [o for o in w.anc if o.kind=="offer" and o.by==w.by and o.t!=o.by]:
                    a=R.Op(t.t,1,"accept",t,None,[t]); wd+=1; wdbad+= R.Log(ops|{a},seen+[a]).state()!=st
    print('one solution tried',one,'bad',bad,'| orders',o_same,'differ with two self-offers',o_two,'without',o_bad,'| withdrawn, accepted late',wd,'changed',wdbad)
if mode=='two':       # many offers, few names, so that one account accepts two offers of one reign
    R.KINDS=["add"]*3+["remove"]*5+["role"]*4+["offer"]*8+["accept"]*14+["mute","leave","devices"]
    def ro(g,acc,view,who,dev,kind=None):
        o=base(g,[a for a in acc if a in "OAB"] if g.random()<.7 else acc,view,who,dev,kind); return o
    R.rnd_op=ro
    both=0; bad=[]; one=0; diff=0
    for s in range(first,first+N):
        ops,seen=R.rnd(s,9); L=R.Log(ops,seen); st=L.state()
        dbl=any(x and len({a.t for a in x})>1 for x in L.starts); g=random.Random(s)
        acc=[o for o in ops if o.kind=="accept"]
        for x in L.starts:
            if x and len({a for a in x})>1: both+=1; break
        if sum(o.kind not in R.FREE for o in ops)<=10:
            sol=L.solutions(); one+=1
            if len(sol)!=1 or sol[0]!=L.st: bad.append(('sol',s))
        for _ in range(8):
            o2=sorted(acc,key=lambda o:o.id); g.shuffle(o2); q=[]
            while o2: a=next(x for x in o2 if not any(y in x.anc for y in o2)); o2.remove(a); q.append(a)
            M=R.Log(ops,q)
            if M.reigns==L.reigns: 
                diff+=1
                if M.state()!=st: bad.append(('order',s))
    print(first,N,'one account started a reign twice:',both,'solutions tried',one,'orders with the same owners',diff,'bad',len(bad),bad[:3])
if mode=='again':
    done=bad=0; ex=[]
    for s in range(first,first+N):
        g=random.Random(s); n=1+s%9; ops,h=R.base("D","E","X","Y"); ops=set(ops); own,tip=("O",h); mute={}; late=None
        for _ in range(n):
            to=g.choice([p for p in "ODE" if p!=own]); t=R.Op(own,1,"offer",to,None,[tip]); ops.add(t)
            if g.random()<.6: late=R.Op(own,2,g.choice(["remove","mute","unmute"]),g.choice("XY"),None,[g.choice([tip,t])]); ops.add(late)      # the owner's other device, too late
            tip=R.Op(to,1,"accept",t,None,[t]); ops.add(tip); own=to
            if g.random()<.7:
                k,x=g.choice(["mute","unmute"]),g.choice("XY"); tip=R.Op(own,1,k,x,None,[tip]+([late] if late else [])); ops.add(tip); mute[x]=k=="mute"
        want={x:(R.ADMIN,False) for x in "ODE"}; seen_={own}|{o.by for o in ops if o.kind=="offer"}
        want={x:(R.OWNER if x==own else R.ADMIN if x in seen_ or x=="O" else R.MEMBER,False) for x in "ODE"}|{x:(R.MEMBER,mute.get(x,False)) for x in "XY"}
        st=R.Log(ops).state(); done+=1
        if st[0]!=own or dict(st[1])!=want: bad+=1; ex.append((s,n))
    print(first,N,'honest groups that changed hands 1 to 9 times:',done,'wrong',bad,ex[:4])
