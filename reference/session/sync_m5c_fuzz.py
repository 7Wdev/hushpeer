"""M5c's storage rules in the sync model (sync_sm.py; docs/spec/M5c-layouts.md §4 at a65adaa8, without
HeardAhead): random histories with three own devices over links that lose and reorder, then quiet
days with repair, as sync_fuzz.py does for kinds 1 to 20.

    python sync_m5c_fuzz.py SEEDS [long] [cap N] [tomb DAYS] [newids] [camesfirst]

Came ids (M5c-layouts s.4 at e11e4680): a Came's counter is the highest that its device knew when
the account came, not a new one. A request stands as a claim on the device that took it, with the
time and the clock of when it came; the Cames are said when the account is proven (ContactAdded),
or at a block of it, maybe days later, maybe twice; a claim may lapse. "newids": the old way, each
Came a new op said at once.

"tomb DAYS" sets SYNC_TOMBSTONE to that many days (90 in the spec), so that removals and block
pairs shrink within ordinary histories, and Came rows that only their key keeps come up; the fresh
device is then not asked, since shrinking goes by each device's own time.

Ops: ContactAdded with its Came (way 1 to 4), ContactRemoved, Block and Unblock, Mark, Answered,
LinkShared, DoorOpened, DoorList, BlockedBy (stands, and its end), a personal link made and given
up (kind 8 with a value that says "personal", kind 11), a one-time link. CAME_KEPT_MAX is cut to N
(default 2) so that the cut is reached.

Checked at the end: the same rows (kind, key, id) and sync_gone rows on all three; their digests;
on each: no Came or Mark row that nothing keeps, no BlockedBy that stands beside its end, at most
N Came rows kept by their key alone, no Answered without its contact. Without "long" (no gap is
over 90 days, so nothing shrinks): also the rows of a fresh device that gets every op made, in a
random order, twice ("whatever the order"), for M5c's own kinds; kind 25 goes with kinds 2 and 3
under M5a's orphan rule (with no ContactAdded row left they go, whatever their ids), which depends on
the order, so a fresh device's rows of those kinds are only counted. With "long": gaps of 95 days, so removals and block
pairs shrink and what they kept goes; then the same rows on all.
"""
from __future__ import annotations

import random
import sys

import sync_wire as W
from sync_sm import Device, K_BLOCKED_BY, K_CAME, K_MARK, personal

H = 3_600_000
DAY = 24 * H
ACC = [bytes([0x10 + i]) * 32 for i in range(4)]
OTHERS = [bytes([0x60 + i]) * 32 for i in range(2)]      # accounts that blocked us
OWN = b"\x99" * 32
TAGS = [bytes([0x40]) * 8, bytes([0x41]) * 8]           # 0: the personal link, 1: a one-time link
GROUP = bytes([0x77]) * 32
CAMES_FIRST = "camesfirst" in sys.argv


def came_key(acct, at, way, r):
    by = {1: W.u32(r.randrange(1, 4)) + bytes(28), 2: W.u32(0x40000001) + bytes(28),
          3: GROUP, 4: ACC[(ACC.index(acct) + 1) % len(ACC)]}[way]
    return W.key_bytes(23, acct, at, way, by)


def history(seed, steps=30, loss=0.3, long=False, cap=2, newids=False, snap_at=None):
    r = random.Random(seed)
    ids = [bytes([0xA0 + i]) * 16 for i in range(3)]
    ds = {i: Device(i.hex()[:2], i, OWN, b"\x07" * 32, ids) for i in ids}
    for d in ds.values():
        d.came_kept_max = cap
    gaps = (60_000, H // 2, 2 * H, 30 * H) + ((95 * DAY,) if long else ())
    now, made, wire, log = 1_800_000_000_000, [], [], []

    def post(frm, outs):
        for to, it in outs:
            wire.append((to, frm, it))

    def deliver(lossy):
        n = 0
        while wire:
            n += 1
            assert n < 40000, "message storm"
            k = r.randrange(len(wire)) if lossy else 0
            to, frm, it = wire.pop(k)
            if lossy and r.random() < loss and it[0] == "op":
                log.append((now, frm, to, ("lost",) + it[1:]))
                continue
            log.append((now, frm, to, it))
            post(to, ds[to].recv(frm, it, now))

    def mk(d, kind, key, val):
        op = d.make(kind, key, val, now)
        made.append(op)
        return op

    def say(d, key, counter):
        op = d.say_came(key, ("came",), counter, now)
        made.append(op)
        if r.random() < 0.15:                            # said twice (at proof and at a block): one
            made.append(d.say_came(key, ("came",), counter, now))

    claims = {i: {} for i in ids}                         # device -> account -> [(Came key, clock)]
    snap = None

    def came(d, a, way):
        key = came_key(a, now, way, r)
        if newids:
            mk(d, 23, key, ("came",))
        else:
            claims[d.dev].setdefault(a, []).append((key, d.clock))

    def prove(d, a):
        for key, c in claims[d.dev].pop(a, []):
            say(d, key, c)

    bb = {a: [0, None] for a in OTHERS}                    # BlockedBy: s_id number, state
    for step in range(steps):
        if step == snap_at:
            snap = [d0._rebuild(k, key) for (k, key) in sorted(ds[ids[0]].lww) if k in (K_CAME, K_MARK)
                    for d0 in [ds[ids[0]]]]
        now += r.choice(gaps)
        d = ds[r.choice(ids)]
        a = r.choice(ACC)
        contact, blocked = (1, a) in d.lww, d.blocked(a)
        k = r.choice(["add", "add", "remove", "block", "unblock", "mark", "answered", "shared", "opened",
                      "list", "blocked_by", "link", "unlink", "came_again", "request", "prove", "lapse"])
        if k == "add" and not contact and not blocked:      # comes and is proven at once
            if newids:
                mk(d, 1, a, "c")
                mk(d, 23, came_key(a, now, r.choice((1, 1, 2, 3, 4)), r), ("came",))
            else:
                came(d, a, r.choice((1, 1, 2, 3, 4)))
                mk(d, 1, a, "c")
                prove(d, a)
        elif k == "request" and not contact and not blocked and not newids:   # a claim, proven later
            came(d, a, r.choice((1, 2, 3, 4)))
        elif k == "prove" and claims[d.dev].get(a) and not contact and not blocked:
            mk(d, 1, a, "c")
            prove(d, a)
        elif k == "lapse" and claims[d.dev].get(a):
            claims[d.dev].pop(a)
        elif k == "came_again" and contact:                  # another device lets it in as well
            if newids:
                mk(d, 23, came_key(a, now, r.choice((1, 2)), r), ("came",))
            else:
                say(d, came_key(a, now, r.choice((1, 2)), r), d.clock)
        elif k == "remove" and contact:
            mk(d, 4, a, None)
        elif k == "block" and not blocked:
            # the claim's Cames after the Block: said before it they find nothing that keeps
            # their account and are dropped on the device itself (CAMES_FIRST shows it)
            if CAMES_FIRST:
                prove(d, a)
            mk(d, 5, a, ("b",))
            prove(d, a)
        elif k == "unblock" and blocked:
            made.extend(d.unblock(a, now))
        elif k == "mark" and (contact or blocked):
            mk(d, 24, a + r.choice(ids), r.randrange(99))
        elif k == "answered" and contact:
            mk(d, 25, a, None)
        elif k == "shared":
            mk(d, 26, W.u32(r.randrange(1, 4)), r.randrange(99))
        elif k == "opened":
            mk(d, 27, r.choice((bytes(32), GROUP)) + W.u64(now), None)
        elif k == "list":
            mk(d, 29, bytes(1), r.randrange(99))
        elif k == "blocked_by":
            o = r.choice(OTHERS)
            n, st = bb[o]
            if st == 1 and r.random() < 0.6:
                bb[o][1] = 2
            else:
                bb[o] = [n + 1, 1]
            n, st = bb[o]
            mk(d, 31, o + W.u64(n) + W.u8(st), None)
        elif k == "link":
            t = r.choice(TAGS)
            if (8, t) not in d.lww and (11, t) not in d.lww:
                mk(d, 8, t, ("personal", 1) if t == TAGS[0] else 7)
        elif k == "unlink":
            t = r.choice(TAGS)
            if (8, t) in d.lww:
                mk(d, 11, t, None)
        x, y = r.sample(ids, 2)
        post(x, ds[x].link_up(y, now))
        post(y, ds[y].link_up(x, now))
        deliver(True)
        ds[x].link_down(y)
        ds[y].link_down(x)
    for x in ids:
        for y in ids:
            if x != y:
                post(x, ds[x].link_up(y, now))
    deliver(False)
    for h in range(24 * (100 if long else 6)):
        now += H
        for x in ids:
            post(x, ds[x].tick(now))
            if h % 24 == 0:
                post(x, ds[x].trigger(now, "daily"))
        deliver(False)
    return ds, made, now, log, r, snap


def rows(d):
    return sorted((k, key, r["id"]) for (k, key), r in d.lww.items())


def invariants(d, cap):
    bad = []
    key_only = 0
    for (k, key) in d.lww:
        if k in (K_CAME, K_MARK):
            why = d._lives(k, key)
            if not why:
                bad.append(f"kind {k} row that nothing keeps")
            key_only += why == "key"
        if k == K_BLOCKED_BY and key[40] == 1 and (K_BLOCKED_BY, key[:40] + b"\x02") in d.lww:
            bad.append("BlockedBy stands beside its end")
        if k == 25 and (1, key) not in d.lww:
            bad.append("Answered without its contact")
    if key_only > cap:
        bad.append(f"{key_only} Came rows kept by their key alone")
    return bad


def oracle(made, now, r, cap):
    """A fresh device that gets every op made, in a random order, twice."""
    ids = [bytes([0xA0 + i]) * 16 for i in range(3)]
    f = Device("F", b"\xF0" * 16, OWN, b"\x07" * 32, ids)
    f.came_kept_max = cap
    for _ in range(2):
        order = made[:]
        r.shuffle(order)
        for op in order:
            f.recv(op[4], op, now)
    return f


def merge_backup(ds, snap, now):
    """An older backup's section 11 (device 0's Came and Mark rows at a step of the history) merged
    into device 2 at the end: none of its rows may go, and after a repair all agree again."""
    devs = list(ds.values())
    d2 = devs[2]
    before = {(k, key) for (k, key) in d2.lww if k in (K_CAME, K_MARK)}
    order = snap[:]
    random.Random(len(snap)).shuffle(order)
    for op in order:
        d2._apply(None, op, now, local=True)
    bad = []
    if not before <= {(k, key) for (k, key) in d2.lww if k in (K_CAME, K_MARK)}:
        bad.append("a backup merge took a Came or Mark row")
    wire = []
    ids = list(ds)
    for x in ids:
        for y in ids:
            if x != y:
                wire += [(o[0], x, o[1]) for o in ds[x].link_up(y, now)]
    for h in range(24 * 3):
        now += H
        for x in ids:
            wire += [(o[0], x, o[1]) for o in ds[x].tick(now)]
            if h % 24 == 0:
                wire += [(o[0], x, o[1]) for o in ds[x].trigger(now, "daily")]
        n = 0
        while wire:
            n += 1
            assert n < 40000
            to, frm, it = wire.pop(0)
            wire += [(o[0], to, o[1]) for o in ds[to].recv(frm, it, now)]
    if len({tuple(rows(d)) for d in devs}) > 1:
        bad.append("rows differ after a backup merge and a repair")
    return bad


def check(seed, steps, long=False, cap=2, tomb=None, newids=False):
    ds, made, now, log, r, snap = history(seed, steps, long=long, cap=cap, newids=newids,
                                          snap_at=steps // 2)
    devs = list(ds.values())
    bad = []
    if len({tuple(rows(d)) for d in devs}) > 1:
        bad.append("rows differ")
    if len({frozenset(d.gone) for d in devs}) > 1:
        bad.append("sync_gone differs")
    dg = [d.digests() for d in devs]
    if not dg[0] == dg[1] == dg[2]:
        bad.append("digests differ: kinds " + str([k for k in W.DIGEST_KINDS if len({x[k] for x in dg}) > 1]))
    for d in devs:
        bad += invariants(d, cap)
    if not long and tomb is None:
        f = oracle(made, now, r, cap)
        own = (23, 24, 26, 27, 29, 31)
        if [x for x in rows(f) if x[0] in own] != [x for x in rows(devs[0]) if x[0] in own]:
            bad.append("a fresh device with every op has other rows of kinds 23, 24, 26, 27, 29, 31")
        for kinds, what in (((25,), "25"), ((2, 3), "2 and 3")):
            if [x for x in rows(f) if x[0] in kinds] != [x for x in rows(devs[0]) if x[0] in kinds]:
                bad.append(f"(M5a's orphan rule: a fresh device has other rows of kinds {what})")
    # no Came that its account keeps is missing (a removal, a cut or an old id took none)
    for d in devs:
        for op in made:
            if op[1] == K_CAME and d._lives(K_CAME, op[2]) is True and (K_CAME, op[2]) not in d.lww:
                bad.append("a Came that its account keeps is missing")
                break
    ids_of = {}
    for op in made:
        ids_of.setdefault((op[3], op[4]), set()).add((op[1], op[2]))
    stats = {"cames": sum(op[1] == K_CAME for op in made),
             "id_shared": sum(1 for v in ids_of.values() if len(v) > 1)}
    if snap is not None:
        bad += merge_backup(ds, snap, now)
    return bad, ds, made, log, stats


def main():
    n = int(sys.argv[1])
    long = "long" in sys.argv
    cap = int(sys.argv[sys.argv.index("cap") + 1]) if "cap" in sys.argv else 2
    tomb = int(sys.argv[sys.argv.index("tomb") + 1]) if "tomb" in sys.argv else None
    if tomb is not None:
        W.SYNC_TOMBSTONE_MS = tomb * DAY
    newids = "newids" in sys.argv
    res, first, m5c_rows, key_only, st = {}, {}, 0, 0, {"cames": 0, "id_shared": 0}
    for s in range(n):
        for steps in (8, 20, 40):
            bad, ds, made, _, stats = check(s, steps, long, cap, tomb, newids)
            for k in st:
                st[k] += stats[k]
            d0 = next(iter(ds.values()))
            m5c_rows += sum(1 for (k, _) in d0.lww if k >= 23)
            key_only += sum(1 for (k, key) in d0.lww if k == K_CAME and d0._lives(k, key) == "key")
            for b in bad:
                res[b] = res.get(b, 0) + 1
                first.setdefault(b, (s, steps))
    print(f"{n} seeds x 3 lengths{' (long)' if long else ''}, cap {cap}"
          f"{f', tombstone {tomb} days' if tomb else ''}: {m5c_rows} M5c rows at the end, {key_only} Came rows "
          f"kept by their key alone; {st['cames']} Cames said, {st['id_shared']} ids that two or more ops share"
          f"{' (newids)' if newids else ''}")
    for b, c in sorted(res.items()):
        print(f"  {b}: {c} (first: seed {first[b][0]}, {first[b][1]} steps)")
    if not any(not b.startswith("(") for b in res):
        print("  all hold")


if __name__ == "__main__":
    main()
