"""Version 15's ways: accounts that sat in a common group before the first block, and V following the app's tip to
share a new copy. The door's own arithmetic is ways.py's."""
import random, statistics as S
from ways import raised, FIRST, CAP
def year(seed, sleepers=0, repost=False, found=1 / 24, groups_shut_for="new", T=365.0):
    """sleepers: accounts of Tom's that joined the common group before V blocked him. repost: V shares a new public copy a day
    after each one that leads to the door. found: days until Tom sees it."""
    r = random.Random(seed); w = 0.0; last = -1e9; t = 0.0; n = 0; free = [(0.0, "link"), (r.expovariate(1 / 30), "public")]
    first = None
    while True:
        cand = [(max(t, a), k) for a, k in free]
        if first is not None and sleepers > 0 and groups_shut_for == "new": cand.append((t, "sleeper"))     # was there before: goes past
        cand.append((max(t, last + w), "door"))
        at, k = min(cand, key=lambda x: x[0])
        at += r.expovariate(24 / 1)                                  # V needs an hour to be fed up
        if at > T: return n
        if k == "sleeper": sleepers -= 1
        elif k != "door":
            free.remove(next(x for x in free if x[1] == k and max(t, x[0]) <= at))
            if k == "public" and repost: free.append((at + 1 + r.expovariate(1 / found), "public"))
        n += 1; w = raised(w, at - last, FIRST, CAP); last = at; t = at; first = first if first is not None else at
def line(name, **kw): x = [year(s, **kw) for s in range(200)]; print(f"   {name:86} {S.mean(x):6.1f} comebacks a year, {max(x)} at most")
print("1. Accounts that sat in a common group before the first block (who was there before goes past)")
for k in (0, 5, 20, 100): line(f"{k} of them", sleepers=k)
line("100 of them, if everybody in the group whom V never answered goes to the door", sleepers=100, groups_shut_for="all")
print("2. V follows the tip 'share a new one there?' for a public copy")
line("never"); line("each time, a day later; he sees it within an hour", repost=True); line("each time, a day later; he sees it within a week", repost=True, found=7.0)
