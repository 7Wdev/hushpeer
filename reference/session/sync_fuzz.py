"""Convergence fuzz (Stand-in): three own devices make random ops over links that lose and reorder;
then quiet days with no loss. All must end with equal digests, blocks, contacts and own key set.
Usage: python sync_fuzz.py SEEDS [-] [long|small] [LINES]. BLAKE2b stands in for BLAKE3, for speed.

Taken from the Stand-in's comment on issue #1 (2026-12-16 23:03Z). The one change (orch's ruling):
the orphan rule is now built into sync_sm.Device._apply, so the monkeypatch and its "orphan" switch
are gone. The second argument is kept, so the Stand-in's command lines still work, and is ignored.
Known residue (orch): with gaps over 90 days ("long"), a kind 4 or 11 digest can stay different."""
import hashlib, random, sys
import sync_wire as W
from sync_sm import Device
W.key_hash = lambda shk, kind, key: hashlib.blake2b(bytes([kind]) + key, key=shk, digest_size=8).digest()
W.digest = lambda kind, es: hashlib.blake2b(bytes([kind]) + b"".join(es), digest_size=16).digest()
H = 3_600_000
ACC = [bytes([0x10 + i]) * 32 for i in range(3)]
OWN = b"\x99" * 32


import sync_repair
INV = [bytes([0x40 + i]) * 8 for i in range(3)]


def run(seed, steps=40, loss=0.3, kinds="all", days=6, gaps=(60_000, H // 2, 2 * H, 30 * H)):
    r = random.Random(seed)
    ids = [bytes([0xA0 + i]) * 16 for i in range(3)]
    ds = {i: Device(i.hex()[:2], i, OWN, b"\x07" * 32, ids) for i in ids}
    now, log = 1_800_000_000_000, []
    wire = []                                       # (to, from, item)

    def post(frm, outs):
        for to, it in outs:
            wire.append((to, frm, it))

    def deliver(lossy):
        n = 0
        while wire:
            n += 1
            assert n < 20000, "message storm"
            k = r.randrange(len(wire)) if lossy else 0
            to, frm, it = wire.pop(k)
            if lossy and r.random() < loss:
                if it[0] == "op":
                    log.append(f"LOST {frm.hex()[:2]}->{to.hex()[:2]} {name(it)}")
                continue
            if it[0] == "op":
                log.append(f"     {frm.hex()[:2]}->{to.hex()[:2]} {name(it)}")
            post(to, ds[to].recv(frm, it, now))

    def name(op):
        v = op[5]
        return f"kind {op[1]} key {op[2][:1].hex()} id ({op[3]},{op[4].hex()[:2]})" + (f" names ({v[0]},{v[1].hex()[:2]})" if op[1] == 6 else "")

    for _ in range(steps):
        now += r.choice(gaps)
        d = ds[r.choice(ids)]
        a = r.choice(ACC)
        k = r.choice([1, 1, 2, 3, 4, 5, 6, 7, 8, 8, 9, 10, 11, 13] if kinds == "all" else kinds)
        have = (1, a) in d.lww
        op = None
        if k == 1 and not have and not d.blocked(a):
            op = d.make(1, a, "c", now)
        elif k == 3 and have:
            op = d.make(3, a, r.randrange(99), now)
        elif k == 4 and have:
            op = d.make(4, a, None, now)
        elif k == 5 and not d.blocked(a):
            op = d.make(5, a, None, now)
        elif k == 6 and d.blocked(a):
            op = d.make(6, a, d.lww[(5, a)]["id"], now)
        elif k == 2 and have:
            op = d.make(2, a + r.choice(ids), r.randrange(99), now)
        elif k == 7:
            c = d.lww.get((7, OWN))
            mv, av = (c["val"][0], c["val"][1]) if c else (1, 0)
            op = d.set_aks(mv, av + 1, r.randbytes(318), now)
        elif k in (8, 9, 10, 11):
            t = r.choice(INV)
            hi = (8, t) in d.lww
            if (k == 8) != hi and not (k == 8 and (11, t) in d.lww):
                op = d.make(k, t + (bytes([0, 0, 0, r.randrange(3)]) if k == 10 else b""), r.randrange(99), now)
        elif k == 13:
            op = d.make(13, b"\x01", r.randrange(99), now)
        if op:
            log.append(f"MAKE {d.name} {name(op)}")
        x, y = r.sample(ids, 2)                     # a link between two devices comes up, then goes
        post(x, ds[x].link_up(y, now)); post(y, ds[y].link_up(x, now))
        deliver(True)
        ds[x].link_down(y); ds[y].link_down(x)
    for x in ids:                                   # all links up, nothing lost
        for y in ids:
            if x != y:
                post(x, ds[x].link_up(y, now))
    deliver(False)
    for h in range(24 * days):
        now += H
        for x in ids:
            post(x, ds[x].tick(now))
            if h % 24 == 0:
                post(x, ds[x].trigger(now, "daily"))
        deliver(False)
    dg = [ds[x].digests() for x in ids]
    bl = [tuple(ds[x].blocked(a) for a in ACC) for x in ids]
    co = [tuple((1, a) in ds[x].lww for a in ACC) for x in ids]
    bad = []
    if len({ds[x].lww[(7, OWN)]["val"] if (7, OWN) in ds[x].lww else None for x in ids}) > 1:
        bad.append("own key set differs")
    if not dg[0] == dg[1] == dg[2]:
        bad.append("digests differ: kinds " + str([k for k in W.DIGEST_KINDS if len({d[k] for d in dg}) > 1]))
    if len(set(bl)) > 1:
        bad.append(f"blocks differ {bl}")
    if len(set(co)) > 1:
        bad.append(f"contacts differ {co}")
    return bad, log


if __name__ == "__main__":
    n = int(sys.argv[1])
    OPT = {}
    if len(sys.argv) > 3:
        if "long" in sys.argv[3]:
            OPT = dict(gaps=(60_000, 2 * H, 30 * H, 95 * 24 * H), days=8)
        if "small" in sys.argv[3]:
            W.SYNC_LIST_MAX = 2
            sync_repair.SYNC_RESEND_MAX = W.SYNC_RESEND_MAX = 2
            OPT["days"] = 12
    res, ex = {}, {}
    for s in range(n):
        for steps in (6, 12, 40):
            bad, log = run(s, steps, **OPT)
            for b in bad:
                key = b if "kinds" in b else b.split(" [")[0]
                res[key] = res.get(key, 0) + 1
                if key not in ex or len(log) < len(ex[key][2]):
                    ex[key] = (s, steps, log, b)
    print("runs", n * 3, "failures", res)
    for k, (s, st, log, b) in ex.items():
        print("---", k, "seed", s, "steps", st, b)
        print("\n".join(log[:int(sys.argv[4]) if len(sys.argv) > 4 else 30]))
