"""Cases for the door under RIDC (orch, 2026-12-30), with op ids, so that door.rs can be checked:
hand cases (door_time.py's a1, a2, a3, d1, d2, seed 98, and two devices that let the same account
in, the later one with a lower counter, and orch's hole of 2026-12-31: a Came dated after its own
account's word, with both orders of the counters, and the same for a friend's rests) and random
histories (door_laws_ridc.py's), each asked at several moments. Answers by door.py with RIDC.

    python door_kat.py [inputs_path [results_path]]
        defaults: ../vectors/m5c-door-ridc-inputs.kat and ../transcripts/m5c-door/m5c-door-ridc.kat

RIDC, as the door works it out on a device whose clock shows `now`, from all the ops it has:
- a time of a Came, a Block or a DoorOpened that is later than now counts as now (rule 1);
- an Open now or a Let members ends exactly the words whose op id is below its own (rule 2);
- an account came after an earlier word if one of its Cames by a public copy, at or before the
  time of its own word, is at or after the earlier word's time, or has a counter at least the
  earlier word's (rule 3);
- everything else as M5c-blocking.md §3.4 "Exactly".

Format, one case after another, a blank line between:
    case <name>
    op <counter>.<device> came who=<account> way=<way> at=<ms>
    op <counter>.<device> block who=<account> person=<person> again=<0|1> at=<ms>
    op <counter>.<device> open at=<ms>                       Open now
    op <counter>.<device> let group=<n> at=<ms>              Let members write to me again
    ask now=<ms> remembers=<0|1> <way>=<answer> ...          (results file only: the answers)
    ask now=<ms>                                             (inputs file)
An op id is (counter, device); device k is the device_id of 16 bytes k + 1, so ids order as
(counter, device). A block with again=1 is a word ("keeps coming back"). Ways: public:<name>,
given:<name>, group:<name>, friend:<account> (an introduction by that account); names are labels.
Case a3 is RIDC's one known gap: an Open now from a clock ahead, with a higher counter, that the
device of the next word hadn't heard, ends that word. Answers: in, wait:<until>
(a public copy's door is shut until then, by the door's now: for a word whose time counts as now
the end moves on with the clock), plain:<until> (the friend's introductions don't count until then),
new (a new key is needed; for a group: by those V has written to, nobody here). Every way that
some op names is asked, and the introductions of every blocked account.
"""
from __future__ import annotations

import os
import random
import sys
from dataclasses import replace

import door as D
import door_laws as L
import door_laws_ridc as R
import door_time as T

HOUR, DAY = D.HOUR, D.DAY
SAME_MS_BY = os.environ.get("HP_DOOR_SAME_MS_BY", "id")   # "account": the first results (e2c5f42f)
INTRO_AFTER = os.environ.get("HP_DOOR_INTRO_AFTER", "counter_any")   # "time": 2dbd45fa
CAME_BEFORE = os.environ.get("HP_DOOR_CAME_BEFORE", "time")           # orch's cures: id_below (A), any (B)
CFG = replace(D.TEXT, open_tie="id", came_after="counter_any", times="whole", same_ms_by=SAME_MS_BY,
              intro_after=INTRO_AFTER, came_before_block=CAME_BEFORE)


def answer(ops, now):
    return D.answer([(min(o[0], now),) + o[1:] for o in ops], now, CFG)


def way(k):
    kind, n = k
    return {"public": "public", "given": "given", "group": "group", "intro": "friend"}[kind] + f":{n}"


def rows(ops):
    """door ops -> rows; a block and its word (the same counter and device) are one row."""
    words = {o[1][:2] for o in ops if o[2] == "word"}
    blocks = {o[1][:2] for o in ops if o[2] == "block"}
    assert words <= blocks, "a word without its block"
    out = []
    for o in sorted(ops, key=lambda o: o[1]):
        c, d = o[1][0], o[1][1]
        i = f"{c}.{d}"
        if o[2] == "came":
            out.append(f"op {i} came who={o[3]} way={way(o[4])} at={o[0]}")
        elif o[2] == "block":
            out.append(f"op {i} block who={o[3]} person={o[4]} again={int((c, d) in words)} at={o[0]}")
        elif o[2] == "open_now":
            out.append(f"op {i} open at={o[0]}")
        elif o[2] == "let_members":
            out.append(f"op {i} let group={o[3]} at={o[0]}")
        elif o[2] != "word":
            raise ValueError(o)
    ids = [o[1][:2] for o in ops if o[2] != "word"]
    assert len(set(ids)) == len(ids), "two ops with one id"
    return out


def ans_text(a):
    if a[0] == "in" or a[0] == "trickle":
        return "in"
    if a[0] == "wait":
        return f"wait:{a[1]}"
    if a[0] == "plain":
        return f"plain:{a[1]}"
    return "new"


def asks(ops, nows):
    out_in, out_res = [], []
    for now in nows:
        a = answer(ops, now)
        keys = sorted((k for k in a if k != "remembers"), key=lambda k: (k[0], str(k[1])))
        out_in.append(f"ask now={now}")
        out_res.append(f"ask now={now} remembers={int(a['remembers'])} "
                       + " ".join(f"{way(k)}={ans_text(a[k])}" for k in keys))
    return out_in, out_res


# --- hand cases ----------------------------------------------------------------------------------
def hand_ops(h):
    return [o for o in h.ops]


def hand_cases():
    P, F, G, K = T.P, T.F, T.G, T.K
    cases = []
    Y4 = T.Y4

    def H():
        return T.Hand()

    # a1: a device four years ahead blocks a seller (no word)
    h = H()
    T.tom_chain(h)
    cases.append(("a1_before", list(h.ops), [5 * DAY]))
    h.add(1, 4 * DAY + Y4, [("came", "seller", K)])
    h.add(1, 4 * DAY + Y4 + HOUR, [("block", "seller", "seller")])
    cases.append(("a1_after", list(h.ops), [5 * DAY, 15 * DAY, 93 * DAY]))
    # a2: Open now from four years ahead, heard; Tom again
    h = H()
    T.tom_chain(h)
    h.add(1, 5 * DAY + Y4, [("open_now",)], saw=[0])
    h.add(0, 6 * DAY, [("came", "tom3", P)], saw=[1])
    h.add(0, 6 * DAY + HOUR, [("block", "tom3", "tom"), ("word", "tom3")])
    cases.append(("a2", list(h.ops), [5 * DAY + HOUR, 6 * DAY + 2 * HOUR, 70 * DAY]))
    # a3: the same, not heard, device 1's counter 20; and with right clocks
    for name, t_open in (("a3", 5 * DAY + Y4), ("a3_right_clocks", 5 * DAY)):
        h = H()
        T.tom_chain(h)
        h.add(1, t_open, [("open_now",)], counter=20, saw=[0])
        h.add(0, 6 * DAY, [("came", "tom3", P)])
        h.add(0, 6 * DAY + HOUR, [("block", "tom3", "tom"), ("word", "tom3")])
        cases.append((name, list(h.ops), [6 * DAY + 2 * HOUR, 30 * DAY]))
    # d1: a word from a device ahead; Open now on device 0
    for name, ahead in (("d1_day", DAY), ("d1_four_years", Y4)):
        h = H()
        h.add(0, 0, [("came", "tom0", P)])
        h.add(1, HOUR + ahead, [("block", "tom0", "tom"), ("word", "tom0")], saw=[0])
        cases.append((name + "_before_open", list(h.ops), [3 * HOUR, HOUR + ahead + HOUR]))
        h.add(0, 4 * HOUR, [("open_now",)], saw=[1])
        cases.append((name + "_after_open", list(h.ops), [5 * HOUR, HOUR + ahead + HOUR]))
    # d2: a group
    h = H()
    h.add(0, 0, [("came", "max", G)])
    h.add(1, HOUR + DAY, [("block", "max", "max"), ("word", "max")], saw=[0])
    cases.append(("d2_before_let", list(h.ops), [3 * HOUR]))
    h.add(0, 4 * HOUR, [("let_members", "G")], saw=[1])
    cases.append(("d2_after_let", list(h.ops), [5 * HOUR, 2 * DAY]))
    # two of V's devices let the same account in, the later one with a lower counter (rule 3: any
    # of its Cames)
    pub = ("public", "p")
    ops = [
        (0, (1, 0, 1), "came", "a1", pub),
        (DAY, (2, 0, 2), "block", "a1", "T"), (DAY, (2, 0, 3), "word", "a1"),
        (0, (3, 2, 7), "came", "x", pub),
        (2 * DAY, (50, 1, 4), "came", "a2", pub),
        (3 * DAY, (40, 2, 5), "block", "x", "X"), (3 * DAY, (40, 2, 6), "word", "x"),
        (4 * DAY, (60, 1, 8), "block", "a2", "T"), (4 * DAY, (60, 1, 9), "word", "a2"),
    ]
    cases.append(("same_account_two_devices_one", ops, [4 * DAY + HOUR, 10 * DAY]))
    ops2 = ops + [(int(2.5 * DAY), (10, 0, 10), "came", "a2", pub)]
    cases.append(("same_account_two_devices_both", ops2, [4 * DAY + HOUR, 10 * DAY]))
    # orch's hole (2026-12-31): V's laptop (device 1), a day ahead, lets Tom in by P (the Came
    # dated tomorrow); the phone (device 0) blocks him today with the word, before the Came has
    # come to it. Then Tom2 comes by P and is blocked with the word. Both orders of the counters
    T0 = 10 * DAY
    for cc, cb in ((5, 9), (9, 5)):
        ops = [
            (T0 + DAY, (cc, 1, 1), "came", "tom", pub),
            (T0, (cb, 0, 2), "block", "tom", "Tom"), (T0, (cb, 0, 3), "word", "tom"),
            (T0 + 3 * HOUR, (13, 0, 4), "came", "tom2", pub),
            (T0 + 4 * HOUR, (14, 0, 5), "block", "tom2", "Tom"), (T0 + 4 * HOUR, (14, 0, 6), "word", "tom2"),
        ]
        cases.append((f"hole_came_{cc}_block_{cb}", ops,
                      [T0 + HOUR, T0 + 4 * HOUR + 1, T0 + DAY + HOUR, T0 + 2 * DAY]))
    # the same for a friend's rests: x0 came by friend F and is blocked with the word on day 1; the
    # laptop, a day ahead, lets x1 in by F (dated day 3, counter 9) after the phone blocked x1 with
    # the word on day 2.5 (counter 5). "Again" for x1's rest: a year by B, 90 days by the time
    fr = ("intro", "F")
    ops = [
        (0, (1, 0, 1), "came", "x0", fr),
        (DAY, (2, 0, 2), "block", "x0", "X"), (DAY, (2, 0, 3), "word", "x0"),
        (3 * DAY, (9, 1, 4), "came", "x1", fr),
        (int(2.5 * DAY), (5, 0, 5), "block", "x1", "X"), (int(2.5 * DAY), (5, 0, 6), "word", "x1"),
    ]
    cases.append(("hole_friend_came_later", ops, [2 * DAY, 3 * DAY + HOUR, 100 * DAY]))
    # seed 98 of door_time: device 0's store at day 16.6, two devices a day off either way
    sc = T.draw(98)
    tau = 1435533656
    w = T.World(sc, sc.clocks, T.RULES["RIDC"], [tau]).run()
    known = w.snaps[(tau, 0)]
    ops = sorted((o for o in known.values() if o[2] != "heard"), key=lambda o: o[1])
    now0 = w.clock(0, tau)
    cases.append(("seed_98_device_0", ops, [now0, now0 + DAY, now0 + 30 * DAY]))
    return cases


def unique_ids(ops):
    """with_ids may give two ops one (counter, device); the second moves up to a free counter (a
    word keeps its block's)."""
    used, out, moved = set(), [], {}
    for o in sorted(ops, key=lambda o: (o[0], o[1][2])):
        c, d, n = o[1]
        if o[2] == "word":
            c, d = moved.get((c, d, o[0], o[3]), (c, d))
        else:
            key0 = (c, d, o[0], o[3]) if o[2] == "block" else None
            while (c, d) in used:
                c += 1
            used.add((c, d))
            if key0:
                moved[key0] = (c, d)
        out.append((o[0], (c, d, n)) + o[2:])
    return out


def random_cases(count, seed):
    rng = random.Random(seed)
    out = []
    for i in range(count):
        ops = R.with_ids(L.history(rng), rng, rng.choice((0, 2, 8, 40)))
        # no takebacks, unblocks or "wrote": an Unblock names a Block by id in the product, and
        # door.py's unblock goes by the order of times
        ops = [o for o in ops if o[2] in ("came", "block", "word", "open_now", "let_members")]
        ops = unique_ids(ops)
        nows = sorted(set(L.moments(rng, ops)))
        out.append((f"random_{i}", ops, nows))
    return out


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ipath = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors", "m5c-door-ridc-inputs.kat")
    rpath = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m5c-door", "m5c-door-ridc.kat")
    head = __doc__.split("Format,")[0].rstrip().splitlines()
    fmt = ("Format," + __doc__.split("Format,")[1]).rstrip().splitlines()
    head_lines = ["# " + l.replace("\u00a7", "s.") if l else "#" for l in head + [""] + fmt]
    ins, res = list(head_lines), list(head_lines)
    if SAME_MS_BY == "id":                    # results only, so that the inputs stay d8a1464d
        res[1:1] = ["# Words of the same ms are in the order of their op ids, for the door and for a",
                    "# friend's rests (orch, 2026-12-31), not of the accounts' ids."]
    if CAME_BEFORE != "time":
        res[1:1] = {"id_below": ["# Cure A: a Came whose op id is below that of the word's Block counts as at or",
                                 "# before the word."],
                    "any": ["# Cure B: every Came of a blocked account counts as at or before its word,",
                            "# whatever its time."]}[CAME_BEFORE]
    if INTRO_AFTER == "counter_any":
        res[1:1] = ["# A friend's rests: an account came by the friend after an earlier word also if",
                    "# that Came's counter is at least the word's (rule 3 for rests)."]
    n_ask = 0
    for name, ops, nows in hand_cases() + random_cases(300, 20261230):
        r = rows(ops)
        a_in, a_res = asks(ops, nows)
        n_ask += len(nows)
        ins += ["", f"case {name}"] + r + a_in
        res += ["", f"case {name}"] + r + a_res
    for path, lines in ((ipath, ins), (rpath, res)):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="ascii", newline="\n") as f:
            f.write("\n".join(lines) + "\n")
    print(f"{ins.count('') } cases, {n_ask} moments -> {ipath}, {rpath}")


if __name__ == "__main__":
    main()
