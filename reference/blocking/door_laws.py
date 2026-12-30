"""The laws of M5c §3.6 over random histories, for door.py under each reading.

    python door_laws.py [histories [seed [readings]]]

A history: up to 8 accounts, keys of the four kinds, a few blocked persons (some with two or
three accounts: "This is Tom"), words, unblocks, words taken back, "Open now", "Let members
write to me again", "wrote"; times over 400 days. Each law is checked at random moments.
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import door as D
from door import DAY, HOUR
from door import TEXT as EXACTLY

# The laws are about what a device answers at a moment from the ops it has then.
TEXT = replace(EXACTLY, times="upto")

FIRST = replace(TEXT, came="last", door_scope="person", intro_count="person", came_tie="strict",
                shift="after", trickle=True, open_tie="position", same_ms="skip")
READINGS = {
    "default": TEXT,
    "my first readings (814ce468)": FIRST,
    "same_ms=skip": replace(TEXT, same_ms="skip"),
    "fg_words=public": replace(TEXT, fg_words="public"),
    "came=last": replace(TEXT, came="last"),
    "door_scope=person": replace(TEXT, door_scope="person"),
    "intro_count=person": replace(TEXT, intro_count="person"),
    "came_tie=strict": replace(TEXT, came_tie="strict"),
    "shift=after": replace(TEXT, shift="after"),
    "trickle": replace(TEXT, trickle=True),
    "open_tie=position": replace(TEXT, open_tie="position"),
    "came=first": replace(TEXT, came="first"),
    "table=floor": replace(TEXT, table="floor"),
    "line=value_floor": replace(TEXT, line="value_floor"),
    "unblock_given=for_good": replace(TEXT, unblock_given="for_good"),
}


def history(rng):
    ops, n = [], [0]

    def add(t, kind, *args):
        n[0] += 1
        ops.append((t, n[0], kind, *args))
        return ops[-1]

    keys = ([("given", f"g{i}") for i in range(3)] + [("public", f"p{i}") for i in range(2)]
            + [("group", "G")] + [("intro", f) for f in ("F1", "F2")])
    accounts = [f"a{i}" for i in range(rng.randint(3, 8))]
    span = 400 * DAY
    persons = []
    for a in accounts:
        t = rng.randrange(span)
        k = rng.choice(keys)
        add(t, "came", a, k)
        if rng.random() < 0.15:                       # by a second key (two devices)
            add(t + rng.randrange(HOUR), "came", a, rng.choice(keys))
        if rng.random() < 0.55:                       # blocked
            tb = t + rng.randrange(1, 20 * DAY)
            prev = [o[0] for o in ops if o[2] == "block" and o[0] >= t]
            if prev and rng.random() < 0.25:
                tb = rng.choice(prev)                 # swept out in one go, at the same ms
            if persons and rng.random() < 0.4:
                p = rng.choice(persons)               # This is Tom
            else:
                p = f"P{len(persons)}"
                persons.append(p)
            add(tb, "block", a, p)
            if rng.random() < 0.8:
                w = add(tb, "word", a)
                if rng.random() < 0.08:
                    add(tb + rng.randrange(DAY), "takeback", w[1])
            if rng.random() < 0.08:
                add(tb + rng.randrange(1, 60 * DAY), "unblock", p)
        if rng.random() < 0.2:
            add(t + rng.randrange(30 * DAY), "wrote", a)
    for _ in range(rng.randint(0, 2)):
        add(rng.randrange(span), "open_now")
    if rng.random() < 0.3:
        add(rng.randrange(span), "let_members", "G")
    # the friends as accounts, sometimes blocked
    if rng.random() < 0.1:
        add(rng.randrange(span), "block", "F1", "PF")
    return ops


def moments(rng, ops):
    ts = sorted({o[0] for o in ops})
    out = [rng.randrange(450 * DAY) for _ in range(3)]
    out += [t + d for t in rng.sample(ts, min(4, len(ts))) for d in (0, 1, HOUR, DAY)]
    return out


def blocked_users(ops, now):
    """keys used by an account that is blocked (and not unblocked) at `now`"""
    L = sorted((o for o in ops if o[0] <= now), key=lambda o: (o[0], o[1]))
    pos = {o[1]: i for i, o in enumerate(L)}
    unb = [(pos[o[1]], o[3]) for o in L if o[2] == "unblock"]
    blocked = {o[3] for o in L if o[2] == "block"
               and not any(p > pos[o[1]] and w == o[4] for p, w in unb)}
    used = {o[4] for o in L if o[2] == "came" and o[3] in blocked}
    return blocked, used


def check(ops, rng, cfg, hit, stat):
    nows = moments(rng, ops)
    base = {now: D.answer(ops, now, cfg) for now in nows}
    # 1. any order, also twice
    sh = list(ops) + rng.sample(ops, min(3, len(ops)))
    rng.shuffle(sh)
    for now in nows[:3]:
        if D.answer(sh, now, cfg) != base[now]:
            hit("1 order")
    for now, a in base.items():
        blocked, used = blocked_users(ops, now)
        if a["remembers"] and not any(o[2] == "word" for o in ops if o[0] <= now):
            hit("the door remembers without a word")
        for k, v in a.items():
            if k == "remembers":
                continue
            # 2. a key that no blocked person used is open
            if k not in used and v[0] != "in":
                hit("2 unused key not open" + (" (intro of a blocked friend)" if k[0] == "intro" and k[1] in blocked else ""))
            # 3. a given key used by a blocked person is dead
            if k[0] == "given" and k in used and v != ("new key",):
                hit("3 given key alive")
            # 7. only a public link makes anybody wait, never longer than 60 days after the last word
            if v[0] in ("wait", "trickle") and k[0] != "public":
                hit("7 wait not public")
            if v[0] == "wait":
                last = max(o[0] for o in ops if o[2] == "word" and o[0] <= now)
                if v[1] > last + 60 * DAY:
                    hit("7 wait past 60 days")
            if v[0] == "trickle":
                last = max(o[0] for o in ops if o[2] == "word" and o[0] <= now)
                stat["trickle_after_last_word_days"] = max(stat.get("trickle_after_last_word_days", 0),
                                                           (now - last) // DAY)
    # 4. nothing that a newcomer does opens anything
    n = max(o[1] for o in ops) + 1
    accs = sorted({o[3] for o in ops if o[2] == "came"})
    keys = sorted({o[4] for o in ops if o[2] == "came"})
    for _ in range(3):
        if rng.random() < 0.5:
            extra = (rng.randrange(450 * DAY), n, "came", f"new{n}", rng.choice(keys))
        else:
            a = rng.choice(accs)
            extra = (rng.randrange(450 * DAY), n, "came", a, rng.choice(keys))
        n += 1
        for now in nows:
            b = D.answer(ops + [extra], now, cfg)
            if any(not D.closed_at_least(b[k], v) for k, v in base[now].items()):
                hit("4 a newcomer opened something")
                break
    # 5. one more word never opens anything
    blk = [o for o in ops if o[2] == "block"]
    if blk:
        for _ in range(2):
            b0 = rng.choice(blk)
            extra = (b0[0] + rng.randrange(0, 40 * DAY), n, "word", b0[3])
            n += 1
            for now in nows:
                b = D.answer(ops + [extra], now, cfg)
                if any(not D.closed_at_least(b[k], v) for k, v in base[now].items()):
                    hit("5 a word opened something")
                    break
    # 9 (3017f557). the same word from a second of V's devices never opens anything
    ws0 = [o for o in ops if o[2] == "word"]
    if ws0:
        w0 = rng.choice(ws0)
        d = rng.choice((0, 1, 1000, HOUR, DAY, 20 * DAY))
        again = [(w0[0] + d, n, "block", w0[3], f"P{n}"), (w0[0] + d, n + 1, "word", w0[3])]
        bl = [o for o in ops if o[2] == "block" and o[3] == w0[3]]
        if bl:
            again[0] = (w0[0] + d, n, "block", w0[3], bl[0][4])
        n += 2
        for now in nows:
            b = D.answer(ops + again, now, cfg)
            if any(not D.closed_at_least(b[k], v) for k, v in base[now].items()):
                hit("9 the same word from a second device opened something")
                break
    # 6. taking a word back leaves nothing of it
    ws = [o for o in ops if o[2] == "word"]
    if ws:
        w = rng.choice(ws)
        tb = (w[0] + rng.randrange(DAY), n, "takeback", w[1])
        n += 1
        without = [o for o in ops if o[1] != w[1]]
        for now in nows:
            if now >= tb[0] and D.answer(ops + [tb], now, cfg) != D.answer(without, now, cfg):
                hit("6 a word taken back left something")
                break
    # 10 (3017f557; 9 before). Open now opens every public link; Let members, a group
    t = rng.randrange(450 * DAY)
    b = D.answer(ops + [(t, n, "open_now")], t, cfg)
    if any(k != "remembers" and k[0] == "public" and v[0] == "wait" for k, v in b.items()):
        hit("10 Open now left a door shut")
    if b["remembers"] != D.answer(ops, t, cfg)["remembers"]:
        hit("10 Open now changed whether the door remembers")
    if any(k != "remembers" and k[0] == "public" and v[0] == "trickle" for k, v in b.items()):
        hit("10 Open now: the door still remembers (trickle)")
    b = D.answer(ops + [(t, n + 1, "let_members", "G")], t, cfg)
    if b.get(("group", "G"), ("in",))[0] != "in":
        hit("10 Let members left the group closed")


def main():
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 2000
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    names = sys.argv[3].split(",") if len(sys.argv) > 3 else list(READINGS)
    base_rng = random.Random(seed)
    hists = [history(base_rng) for _ in range(count)]
    print(f"{len(hists)} histories, seed {seed}", flush=True)
    ref = {i: D.answer(ops, (i * 7919 * DAY // 13) % (450 * DAY), TEXT) for i, ops in enumerate(hists)}
    for name in names:
        cfg = READINGS[name]
        rng = random.Random(seed + 1)
        found, stat = {}, {}

        def hit(k):
            found[k] = found.get(k, 0) + 1

        differ = 0
        for i, ops in enumerate(hists):
            check(ops, rng, cfg, hit, stat)
            now = (i * 7919 * DAY // 13) % (450 * DAY)
            a = D.answer(ops, now, cfg)
            if a != ref[i]:
                differ += 1
        print(f"\n{name}: differs from the default in {differ} histories")
        for k, v in sorted(found.items()):
            print(f"  law {k}: {v}")
        for k, v in stat.items():
            print(f"  {k}: {v}")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
