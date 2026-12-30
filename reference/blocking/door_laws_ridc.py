"""The ten laws of M5c-blocking.md §3.6 for RIDC (orch, 2026-12-30), over door_laws' random sets.

RIDC: rule 1 (a time of kinds 5, 23, 27 later than the device's clock counts as now), an Open now
or a Let members ends exactly the words whose op id is below its own, and an account came after a
word if its Came is at or after the word's time or its counter is at least the word's.

Op ids are (counter, device, n): counters are drawn around the order of the times, with a spread,
so that ops of V's devices that hadn't seen each other are in it too; a word has its block's
(counter, device). The ops that a law adds (a Came, a word, a block and its word from a second
device) get counters drawn from the whole range; an Open now or a Let members that V taps on a
device gets one above all that the device has.

Two ways of seeing: "upto", the device has the ops up to its clock; "clamp", it has them all, and
those with a later time count as now.

    python door_laws_ridc.py [histories [seed [mode [came]]]]     mode: upto | clamp
    came: "last" (the account's last public Came before the word, as door.py), or "any" (any of
    its public Cames before the word)
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import door as D
import door_laws as L
from door import DAY, HOUR

TIMED = {"came", "block", "word", "open_now", "let_members"}
RIDC = replace(D.TEXT, open_tie="id", came_after="counter")


def with_ids(ops, rng, spread):
    """Integer ids -> (counter, device, n); a word takes its block's counter and device."""
    order = sorted(ops, key=lambda o: (o[0], o[1]))
    out, last_block = {}, {}
    for i, o in enumerate(order):
        if o[2] == "word" and o[3] in last_block and last_block[o[3]][0] == o[0]:
            c, d = last_block[o[3]][1]
        else:
            c, d = max(1, i + 1 + rng.randint(-spread, spread)), rng.randrange(3)
        if o[2] == "block":
            last_block[o[3]] = (o[0], (c, d))
        out[o[1]] = (c, d, o[1])
    res = []
    for o in ops:
        o2 = (o[0], out[o[1]], o[2]) + tuple(out[a] if (o[2] == "takeback" and j == 0) else a
                                              for j, a in enumerate(o[3:]))
        res.append(o2)
    return res


class Door:
    def __init__(self, mode, cfg):
        self.mode, self.cfg = mode, cfg

    def view(self, ops, now):
        if self.mode == "upto":
            return [o for o in ops if o[0] <= now]
        # every op it has counts; an Unblock or a takeback names what it ends, so its time is
        # clamped as well (door.py orders them by time)
        return [(min(o[0], now),) + o[1:] for o in ops]

    def answer(self, ops, now):
        return D.answer(self.view(ops, now), now, replace(self.cfg, times="whole"))


def fresh(rng, ops, n):
    top = max(o[1][0] for o in ops) + 3
    return (rng.randrange(1, top), rng.randrange(3), n)


def above(ops, now, door, n, dev=0):
    """The id of an op that V taps now on a device that has what door.view shows."""
    seen = door.view(ops, now)
    return (max([o[1][0] for o in seen] + [0]) + 1, dev, n)


def check(ops, rng, door, hit):
    nows = L.moments(rng, ops)
    base = {now: door.answer(ops, now) for now in nows}
    sh = list(ops) + rng.sample(ops, min(3, len(ops)))
    rng.shuffle(sh)
    for now in nows[:3]:
        if door.answer(sh, now) != base[now]:
            hit("1 order")
    for now, a in base.items():
        seen = door.view(ops, now)
        blocked, used = L.blocked_users(seen, now)
        for k, v in a.items():
            if k == "remembers":
                continue
            if k not in used and v[0] != "in":
                if k[0] == "intro" and k[1] in blocked:
                    hit("(2's exception: a blocked friend's introductions are void)")
                else:
                    hit("2 unused key not open")
            if k[0] == "given" and k in used and v != ("new key",):
                hit("3 given key alive")
            if v[0] in ("wait", "trickle") and k[0] != "public":
                hit("7 wait not public")
            if v[0] == "wait":
                last = max(o[0] for o in seen if o[2] == "word" and o[0] <= now)
                if v[1] > last + 60 * DAY:
                    hit("7 wait past 60 days")
    n = 10 ** 6
    accs = sorted({o[3] for o in ops if o[2] == "came"})
    keys = sorted({o[4] for o in ops if o[2] == "came"})
    # 4. nothing that a newcomer does opens anything: one more Came, of a new account or of one
    # that is there, at any time and with any counter
    for _ in range(4):
        who = f"new{n}" if rng.random() < 0.4 else rng.choice(accs)
        extra = (rng.randrange(450 * DAY), fresh(rng, ops, n), "came", who, rng.choice(keys))
        n += 1
        for now in nows:
            b = door.answer(ops + [extra], now)
            if any(not D.closed_at_least(b[k], v) for k, v in base[now].items()):
                hit("4 one more Came opened something")
                break
    # 4b. aimed: the same account comes once more by a public copy, between its last Came and a
    # word about it, with a low counter (two of V's devices let it in)
    wsa = [w for w in ops if w[2] == "word" and any(o[2] == "came" and o[3] == w[3] and o[4][0] == "public"
                                                    and o[0] <= w[0] for o in ops)]
    for w in rng.sample(wsa, min(2, len(wsa))):
        c0 = max(o[0] for o in ops if o[2] == "came" and o[3] == w[3] and o[4][0] == "public" and o[0] <= w[0])
        pub = [o[4] for o in ops if o[2] == "came" and o[3] == w[3] and o[4][0] == "public"]
        extra = (rng.randint(c0, w[0]), (rng.randint(1, 4), rng.randrange(3), n), "came", w[3], rng.choice(pub))
        n += 1
        for now in nows + [w[0] + 1, w[0] + HOUR]:
            b = door.answer(ops + [extra], now)
            a = base.get(now) or door.answer(ops, now)
            if any(not D.closed_at_least(b[k], v) for k, v in a.items()):
                hit("4 one more Came opened something (aimed)")
                break
    # 5. one more word never opens anything (any time after its block, any counter)
    blk = [o for o in ops if o[2] == "block"]
    if blk:
        for _ in range(3):
            b0 = rng.choice(blk)
            extra = (b0[0] + rng.randrange(0, 40 * DAY), fresh(rng, ops, n), "word", b0[3])
            n += 1
            for now in nows:
                b = door.answer(ops + [extra], now)
                if any(not D.closed_at_least(b[k], v) for k, v in base[now].items()):
                    hit("5 a word opened something")
                    break
    # 9. the same word from a second of V's devices
    ws0 = [o for o in ops if o[2] == "word"]
    if ws0:
        w0 = rng.choice(ws0)
        d = rng.choice((0, 1, 1000, HOUR, DAY, 20 * DAY))
        i = fresh(rng, ops, n)
        bl = [o for o in ops if o[2] == "block" and o[3] == w0[3]]
        again = [(w0[0] + d, i, "block", w0[3], bl[0][4] if bl else f"P{n}"),
                 (w0[0] + d, (i[0], i[1], n + 1), "word", w0[3])]
        n += 2
        for now in nows:
            b = door.answer(ops + again, now)
            if any(not D.closed_at_least(b[k], v) for k, v in base[now].items()):
                hit("9 the same word from a second device opened something")
                break
    # 6. taking a word back leaves nothing of it
    ws = [o for o in ops if o[2] == "word"]
    if ws:
        w = rng.choice(ws)
        tb = (w[0] + rng.randrange(DAY), fresh(rng, ops, n), "takeback", w[1])
        n += 1
        without = [o for o in ops if o[1] != w[1]]
        for now in nows:
            if now >= tb[0] and door.answer(ops + [tb], now) != door.answer(without, now):
                hit("6 a word taken back left something")
                break
    # 10. Open now opens every public link; Let members, a group (tapped on a device that has
    # what this one has)
    t = rng.randrange(450 * DAY)
    b = door.answer(ops + [(t, above(ops, t, door, n), "open_now")], t)
    if any(k != "remembers" and k[0] == "public" and v[0] == "wait" for k, v in b.items()):
        hit("10 Open now left a door shut")
    if b["remembers"] != door.answer(ops, t)["remembers"]:
        hit("10 Open now changed whether the door remembers")
    b = door.answer(ops + [(t, above(ops, t, door, n + 1), "let_members", "G")], t)
    if b.get(("group", "G"), ("in",))[0] != "in":
        hit("10 Let members left the group closed")
    # 8. a friend rests 90 days, and a year if somebody comes by them again after a word: checked
    # as in door_cases; here only that a rest never outlasts 365 days after the last word
    for now, a in base.items():
        for k, v in a.items():
            if k != "remembers" and v[0] == "plain" and v[1] is not None:
                last = max(o[0] for o in door.view(ops, now) if o[2] == "word")
                if v[1] > last + 365 * DAY:
                    hit("8 rest past a year")


def main():
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 300
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    mode = sys.argv[3] if len(sys.argv) > 3 else "clamp"
    came = sys.argv[4] if len(sys.argv) > 4 else "last"
    cfg = replace(RIDC, came_after="counter" if came == "last" else "counter_any")
    rng0 = random.Random(seed)
    t0 = time.time()
    found = {}

    def hit(k):
        found[k] = found.get(k, 0) + 1

    for _ in range(count):
        ops = with_ids(L.history(rng0), rng0, rng0.choice((0, 2, 8, 40)))
        check(ops, random.Random(rng0.random()), Door(mode, cfg), hit)
    print(f"RIDC, {mode}, came={came}: {count} histories, seed {seed}, {time.time() - t0:.0f} s")
    for k, v in sorted(found.items()):
        print(f"  law {k}: {v}")
    if not any(not k.startswith("(") for k in found):
        print("  all laws hold")


if __name__ == "__main__":
    main()
