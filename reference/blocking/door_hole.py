"""orch's hole (2026-12-31) and the two cures, against RIDC with op ids for words of one ms.

The hole: V's laptop, a day ahead, lets Tom in by P (the Came dated tomorrow, counter 5); the phone
blocks him today with the word (counter 9) before the Came has come to it. The Came is later than
the word, so the word is none at the door, and P is never shut by it.
 A. a Came whose op id is below that of the word's Block counts as at or before it;
 B. every Came of the blocked account counts as at or before its word, whatever its time.

    python door_hole.py cases            the hand cases under the three readings
    python door_hole.py pest N [seed]    the old order (accounts' ids) when a pest picks them
    python door_hole.py cost N [seed] [aimed]
        door_laws' random histories (aimed: with Cames dated after their own account's word, see
        aim()): where A and B differ from RIDC, and whether either ever opens something
"""
from __future__ import annotations

import random
import sys
from dataclasses import replace

import door as D
import door_laws as L
import door_laws_ridc as R
import door_kat as K
from door import DAY, HOUR

BASE = replace(K.CFG, same_ms_by="id", intro_after="counter_any")
CURES = {"RIDC": BASE, "A": replace(BASE, came_before_block="id_below"),
         "B": replace(BASE, came_before_block="any")}


def ans(ops, now, cfg, mode="clamp"):
    v = [(min(o[0], now),) + o[1:] for o in ops] if mode == "clamp" else [o for o in ops if o[0] <= now]
    return D.answer(v, now, cfg)


def cases():
    for name, ops, nows in K.hand_cases():
        if not name.startswith("hole"):
            continue
        print(f"{name}:")
        for now in nows:
            row = []
            for r, cfg in CURES.items():
                a = ans(ops, now, cfg)
                row.append(f"{r} P={K.ans_text(a[('public', 'p')])}")
            print(f"  now={now / DAY:7.3f} d  " + "   ".join(row))


def aim(ops, rng):
    """Up to two blocked accounts with a word get one more Came by a public copy or a friend, dated up to two
    days after the word (a device ahead, or one that hadn't heard of the block), with a counter
    from the whole range."""
    pubs = sorted({o[4] for o in ops if o[2] == "came" and o[4][0] in ("public", "intro")},
                  key=str) or [("public", "p0")]
    ws = [o for o in ops if o[2] == "word"]
    top = max(o[1][0] for o in ops) + 3
    extra = []
    for w in rng.sample(ws, min(2, len(ws))):
        extra.append((w[0] + rng.randint(1, 2 * DAY), (rng.randrange(1, top), rng.randrange(3), 10 ** 6 + len(extra)),
                      "came", w[3], rng.choice(pubs)))
    return K.unique_ids(ops + extra)


def cost(count, seed, aimed=False):
    rng0 = random.Random(seed)
    stat = {r: {"moments": 0, "closer": 0, "opener": 0, "hist": 0, "extra_h": 0.0, "by": {}} for r in ("A", "B")}
    moments = 0
    for _ in range(count):
        ops = R.with_ids(L.history(rng0), rng0, rng0.choice((0, 2, 8, 40)))
        ops = [o for o in ops if o[2] in ("came", "block", "word", "open_now", "let_members")]
        ops = K.unique_ids(ops)
        rng = random.Random(rng0.random())
        if aimed:
            ops = aim(ops, rng)
        nows = sorted(set(L.moments(rng, ops)))
        for mode in ("clamp", "upto"):
            base = {now: ans(ops, now, BASE, mode) for now in nows}
            moments += len(nows)
            for r in ("A", "B"):
                st, hit = stat[r], False
                for now in nows:
                    a, b = base[now], ans(ops, now, CURES[r], mode)
                    if a == b:
                        continue
                    st["moments"] += 1
                    hit = True
                    for k in a:
                        if a[k] == b.get(k):
                            continue
                        if not D.closed_at_least(b[k], a[k]):
                            st["opener"] += 1
                            print(f"  {r} OPENS {k} at {now}: {a[k]} -> {b[k]}")
                        else:
                            st["closer"] += 1
                            kk = k if k == "remembers" else k[0]
                            st["by"][kk] = st["by"].get(kk, 0) + 1
                            if k != "remembers" and b[k][0] == "wait":
                                st["extra_h"] += (b[k][1] - (a[k][1] if a[k][0] == "wait" else now)) / HOUR
                st["hist"] += hit
    print(f"{count} histories{' (aimed)' if aimed else ''}, seed {seed}, {moments} moments (clamp and upto)")
    for r, st in stat.items():
        print(f"  {r}: differs at {st['moments']} moments in {st['hist']} history-modes; answers more closed "
              f"{st['closer']} {st['by']}, less closed {st['opener']}; extra wait {st['extra_h']:.0f} h in all")


if __name__ == "__main__":
    if sys.argv[1] == "cases":
        cases()
    elif sys.argv[1] == "pest":
        pass
    else:
        cost(int(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 1, "aimed" in sys.argv)


def pest(count, seed):
    """Words of one ms in the order of the accounts' ids: a pest who picks his accounts' ids picks
    that order. For each history, the answers with the names as they are and with their order
    reversed; the pest has the more open of the two. Against op ids."""
    acc_cfg = replace(BASE, same_ms_by="account")
    rng0 = random.Random(seed)
    n = {"moments": 0, "names_matter": 0, "pest_more_open_than_id": 0, "id_more_open_than_pest": 0}
    for _ in range(count):
        ops = R.with_ids(L.history(rng0), rng0, rng0.choice((0, 2, 8, 40)))
        ops = K.unique_ids([o for o in ops if o[2] in ("came", "block", "word", "open_now", "let_members")])
        rng = random.Random(rng0.random())
        names = sorted({o[3] for o in ops if o[2] in ("came", "block", "word")})
        rev = {a: f"n{len(names) - 1 - i:04d}" for i, a in enumerate(names)}
        back = {v: k for k, v in rev.items()}

        def ren(o):
            o = list(o)
            if o[2] in ("came", "block", "word"):
                o[3] = rev[o[3]]
            if o[2] == "came" and o[4][0] == "intro" and o[4][1] in rev:
                o[4] = ("intro", rev[o[4][1]])
            return tuple(o)

        ops2 = [ren(o) for o in ops]
        for now in sorted(set(L.moments(rng, ops))):
            a1 = ans(ops, now, acc_cfg)
            a2 = {(k if k == "remembers" or k[0] != "intro" else ("intro", back.get(k[1], k[1]))): v
                  for k, v in ans(ops2, now, acc_cfg).items()}
            ai = ans(ops, now, BASE)
            n["moments"] += 1
            if a1 != a2:
                n["names_matter"] += 1
            for k in ai:
                if k in a1 and k in a2:
                    best = a1[k] if D.closed_at_least(a2[k], a1[k]) else a2[k]   # the more open
                    if not D.closed_at_least(best, ai[k]):
                        n["pest_more_open_than_id"] += 1
                    elif not D.closed_at_least(ai[k], best):
                        n["id_more_open_than_pest"] += 1
    print(f"{count} histories, seed {seed} (clamp): {n}")


if __name__ == "__main__" and sys.argv[1] == "pest":
    pest(int(sys.argv[2]), int(sys.argv[3]) if len(sys.argv) > 3 else 1)
