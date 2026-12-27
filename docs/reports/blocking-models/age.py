"""Can a network without a server remember how old an account is? (blocking-draft.md, section 6.3)

Every account gives a fingerprint of itself (a hash) to a few devices that are mostly on
("collectors"). In the first half of a day each collector makes one root of what it got; in the
second half it makes one of all the roots that it heard. Devices pass roots on when they meet, and
each keeps KEEP of them by a lot that only it knows, so nobody can aim at what a device keeps.
Later P shows V the hashes from its fingerprint up to a root that V itself had received back then.

What is counted: how many pairs (P, V) of devices that were on that day have such a root, when V
lists LIST of its roots of that day in its invite. An account does this on DAYS days in a month; each
device has habits of its own, so who is seldom on is seldom on every time. The attacker floods the network with roots of their own that
leave out everybody else. They can't make anybody older, only spoil proofs.
"""
import sys, numpy as np

KEEP, LIST, TO, DAYS = 64, 8, 3, 8

def day(n, online, flood, seed, habits, meet=2):
    rng = np.random.default_rng(seed)
    col = max(2, n // 20)                                       # the first devices: collectors, on 90 %
    p_on = habits.copy(); p_on[:col] = 0.9
    m = col * flood                                             # the attacker's roots
    given = np.zeros((n, col), bool)                            # whose collector root has P's fingerprint
    r1 = np.eye(col, dtype=bool)                                # first roots heard by each collector
    held = np.zeros((n, col + m), bool)                         # second roots kept by each device
    seen = np.zeros((n, col), bool)                             # honest second roots that P heard of
    lot = rng.random((n, col + m), dtype=np.float32)
    was_on = np.zeros(n, bool); inside = None
    for h in range(48):
        on = np.flatnonzero(rng.random(n) < p_on); was_on[on] = True
        if h < 12:
            for d in on:
                if not given[d].any():
                    c = on[on < col]
                    if len(c): given[d, rng.choice(c, min(TO, len(c)), replace=False)] = True
            c = on[on < col]
        elif h < 18:                                            # collectors find each other by meeting
            c = rng.permutation(on[on < col])
            for _ in range(meet):
                for a, b in zip(c[::2], c[1::2]): r1[a] |= r1[b]; r1[b] = r1[a]
                c = rng.permutation(c)
        else:
            if h == 18:
                inside = r1.copy()                              # inside[j]: the first roots in j's second root
                held[np.arange(col), np.arange(col)] = True; seen[np.arange(col), np.arange(col)] = True
                if m: held[rng.integers(0, n, m), col + np.arange(m)] = True
            for _ in range(meet):
                o = rng.permutation(on); k = len(o) // 2; a, b = o[:k], o[k:2 * k]
                u = held[a] | held[b]
                for x in (a, b):
                    seen[x] |= u[:, :col]
                    r = np.where(u, lot[x], 2.0)
                    held[x] = u if u.shape[1] <= KEEP else u & (r <= np.partition(r, KEEP - 1, axis=1)[:, KEEP - 1:KEEP])
    listed = np.zeros_like(held)
    r = np.where(held, rng.random(held.shape), 2.0); idx = np.argsort(r, axis=1)[:, :LIST]
    np.put_along_axis(listed, idx, True, axis=1); listed &= held
    proof = seen & ((given.astype(np.int32) @ inside.T.astype(np.int32)) > 0)      # roots that P has a way up to
    ok = (proof.astype(np.float32) @ (listed[:, :col]).T.astype(np.float32)) > 0      # BLAS: quick
    np.fill_diagonal(ok, False)
    return ok

def month(n, online, flood, seed):
    habits = np.clip(np.random.default_rng(900 + seed).gamma(2, online / 2, n), 0.01, 1.0)
    got, out = np.zeros((n, n), bool), []
    for d in range(DAYS):
        got |= day(n, online, flood, 100 * seed + d, habits); out.append(got.sum() / (n * (n - 1)))
    return out

if __name__ == "__main__":
    print("devices  on (mean)  attacker's roots per honest one   pairs with a proof after 1, 4, 8 days")
    for n, online, flood in [(20, .3, 0), (200, .1, 0), (200, .3, 0), (2000, .1, 0), (2000, .3, 0), (2000, .1, 4), (2000, .1, 20), (2000, .1, 100)]:
        r = np.mean([month(n, online, flood, s) for s in range(20 if n == 20 else 2)], axis=0)
        print(f"{n:7} {online:9.0%} {flood:20} {'':14}" + "".join(f"{100 * r[k - 1]:8.1f} %" for k in (1, 4, 8)))
    print("\nshare of all accounts that are younger than the block, seen t days after it, if the network grows by g a year")
    for g in (1.5, 2, 4):
        print(f"  x{g:<4}", "  ".join(f"{t} days: {100 * (1 - g ** (-(t + 30) / 365)):.0f} %" for t in (0, 30, 90)))
