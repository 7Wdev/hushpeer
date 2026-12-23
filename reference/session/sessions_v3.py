"""Attacks on rule 6 as orch stated it after the Rust side's review ("v3", sessions.py), on the M1
harness. Usage: python sessions_v3.py [name ...]

Measurements, not assertions: each prints messages delivered but not opened, renewals, setup
copies, sessions held and which session each end sends in.
"""

import random
import sys
import time

import sessions
from sessions_sim import DAY, HOUR, MIN, Sim
from sessions_v2 import chat, send_until_renew, summary


def start(name, seed, rule6="v3", delay=(1000, 30000)):
    s = Sim(name, seed, rule6=rule6)
    for k in s.links:
        s.links[k].delay = delay
    s.setup("A1", "B1")
    s.wait(10 * MIN)
    s.send("B1", "A")
    s.wait(10 * MIN)
    s.send("A1", "B")
    s.wait(10 * MIN)
    s.flush()
    return s


# --- 1. which one leaves: A renews twice while B is off ----------------------------------------

def renew_twice_while_off():
    for off_days in (2, 5):
        s = start(f"renew_twice_off_{off_days}", 600)
        s.links[("A1", "B1")].delay = (off_days * DAY, off_days * DAY + HOUR)   # B is off
        s.links[("B1", "A1")].up = False
        n = 0
        for _ in range(6100):
            s.wait(20_000)
            s.send("A1", "B")
            n += 1
        s.tick()
        print(f"  A after 6 100 envelopes: {s.sessions_of('A1')}")
        s.wait(off_days * DAY)
        s.links[("B1", "A1")].up = True
        s.links[("A1", "B1")].delay = (1000, 2000)
        s.send("B1", "A")                # B comes back and writes in the oldest one
        s.flush()
        chat(s, 5)
        summary(s, f"A renews three times while B is off {off_days} days, then B writes in the old one")


# --- 2. the exact limit, both ratchets ---------------------------------------------------------

def exact_limit():
    """Rule 6 off (chains run long): B reads only the first envelope of A's chain c-1 (F), then
    answers; `missing` envelopes later the next one comes, in c-1 (j = 0) or partly in c."""
    for missing in (1998, 1999, 2000, 2001):
        for split in ("all in c-1", "half in c"):
            s = Sim(f"limit_{missing}", 610, renew=False)
            for k in s.links:
                s.links[k].delay = (1, 1)
            s.setup("A1", "B1")
            s.flush()                                 # B reads F, the first of c-1
            L = missing + 1 if split == "all in c-1" else missing // 2 + 1
            j = missing - (L - 1)
            s.links[("A1", "B1")].up = False
            for _ in range(L - 1):
                s.send("A1", "B")                     # the rest of c-1, lost
            s.links[("A1", "B1")].up = True
            s.send("B1", "A")                         # B's answer ends c-1
            s.flush()
            s.links[("A1", "B1")].up = False
            for _ in range(j):
                s.send("A1", "B")                     # the first j of c, lost
            s.links[("A1", "B1")].up = True
            mark = len(s.msgs)
            for _ in range(3):
                s.send("A1", "B")
            s.flush()
            res = [r.split()[4] for r in s.h.out if r.split()[2] == "RECV" and r.split()[1] == "B1"][-3:]
            ec = s.h.devices["A1"].sessions[0].st.ec
            print(f"  missing {missing:4d} ({split:10s}, c-1 = {L}, PN = {ec['PN']}, first of c sent at Ns = {j}): "
                  f"the next three at B: {res}")
    print("  under due at PN + Ns >= 2 000, a chain ends at PN + Ns = 1 999 at most, so at most 1 998 are missing")


# --- 2b. many on their way in both directions ---------------------------------------------------

def both_ways_in_flight():
    for seed in (620, 621, 622):
        s = start(f"both_ways_{seed}", seed)
        for k in s.links:
            s.links[k].delay = (MIN, DAY)
        for _ in range(3):
            for _ in range(1999):
                s.wait(2_000)
                s.send("A1", "B")
                s.send("B1", "A")
            s.wait(DAY)
        s.flush()
        chat(s, 5)
        summary(s, f"3 x 1 999 each way, delays 1 min .. 1 day (seed {seed})")


# --- 4. `known`: the late first setup ------------------------------------------------------------

def late_first_setup():
    """A starts X, its setup late (2 h) and A writes in X; B starts Y; A answers in Y; X's setup
    then reaches B with known = 0. Daily ticks for 10 days."""
    for ticks in (False, True):
        s = Sim("late_first", 630, rule6="v3")
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.links[("A1", "B1")].delay = (2 * HOUR, 2 * HOUR)
        s.setup("A1", "B1")
        for _ in range(3):
            s.wait(1_000)
            s.send("A1", "B")
        s.links[("A1", "B1")].delay = (1000, 2000)
        s.wait(5_000)
        s.setup("B1", "A1")
        s.wait(MIN)
        s.advance(s.t + 30 * MIN)
        for _ in range(5):
            s.wait(MIN)
            s.send("A1", "B")
            s.wait(MIN)
            s.send("B1", "A")
        s.advance(s.t + 2 * HOUR)
        print(f"  after X's setup: A {s.sessions_of('A1')} in {s.sending('A1', 'B1')}; "
              f"B {s.sessions_of('B1')} in {s.sending('B1', 'A1')}; events {[(e[0], e[1]) for e in s.events()]}")
        for day in range(10):
            for _ in range(20):
                s.wait(71 * MIN)
                s.send("A1", "B")
                s.wait(MIN)
                s.send("B1", "A")
            if ticks:
                s.tick()
        s.flush()
        summary(s, f"late first setup, {'daily ticks' if ticks else 'no ticks'}, 10 days of chat")


def late_first_by_resend(loss=0.3, seeds=range(640, 650), days=8):
    """The same made by rule 3: a simultaneous start whose first copy of A's setup is incomplete
    (loss); A re-sends it while it is unanswered, after B's is answered. A message every 10 min,
    a tick a day."""
    for seed in seeds:
        s = Sim("late_by_resend", seed, rule6="v3")
        for k in s.links:
            s.links[k].delay = (1000, 30000)
            s.links[k].loss = loss
        s.setup("A1", "B1")
        s.setup("B1", "A1")
        for day in range(days):
            for i in range(144):
                s.wait(10 * MIN)
                s.send("A1" if i % 2 else "B1", "B" if i % 2 else "A")
            s.tick()
        s.flush()
        ev = [(e[0], e[1]) for e in s.events() if e[1] in ("forgotten", "leave-forgotten", "delete-left")]
        lost = summary(s, f"simultaneous start, {int(loss * 100)}% loss, {days} days (seed {seed}); forget events {ev}")


def both_renew_by_resend(seeds=range(650, 656)):
    """Both ends renew at once under 30% loss: each re-sends its unanswered setup after the other's
    is answered; known is the old session's number, the other's renewal is greater."""
    for seed in seeds:
        s = start("both_renew_loss", seed)
        for k in s.links:
            s.links[k].delay = (1000, 60_000)
            s.links[k].loss = 0.3
        for day in range(3):
            for _ in range(1400):
                s.wait(20_000)
                s.send("A1", "B")
                s.send("B1", "A")
            s.tick()
        s.flush()
        ev = [(e[0], e[1]) for e in s.events() if e[1] in ("forgotten", "leave-forgotten")]
        summary(s, f"both renew under 30% loss, 3 days (seed {seed}); forget events {ev}")


# --- 4b. the losses of v2 again ------------------------------------------------------------------

def superseded_v3():
    import sessions_v2
    s = sessions_v2.start("superseded_v3", 470, "v3")
    s.flush()
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)

    def until_due(frm, to):
        D = s.h.devices[frm]
        peer = [d for d in s.h.devices.values() if d is not D][0]
        while not sessions.due_v3(s.h.active_session(D, (peer.account, peer.device_id))):
            s.wait(1_000)
            s.send(frm, to)
    until_due("B1", "A")
    until_due("A1", "B")
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.flush()
    s.links[("B1", "A1")].up = False
    s.send("B1", "A")
    s.links[("B1", "A1")].up = True
    for _ in range(20):
        s.wait(1_000)
        s.send("B1", "A")
    s.wait(5_000)
    s.links[("B1", "A1")].delay = (2 * HOUR, 2 * HOUR)
    assert send_until_renew(s, "A1", "B") is not None
    s.links[("B1", "A1")].delay = (1000, 2000)
    s.flush()
    chat(s, 5, gap=11 * MIN)
    s.days(4)
    summary(s, "V2-1 under v3: B's renewal superseded before its setup got through")


def forgot_v3():
    import sessions_v2
    for name, before, after in (("correct clock", 0, 0), ("a year ahead before", 365 * DAY, 0),
                                ("set back 30 days", 0, -30 * DAY)):
        s = Sim("forgot_v3", 460, rule6="v3")
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.clock("B1", before)
        s.setup("B1", "A1")
        s.wait(MIN)
        s.flush()
        chat(s, 5)
        s.wait(HOUR)
        s.forget("B1")
        s.clock("B1", after)
        s.setup("B1", "A1")
        s.wait(MIN)
        s.flush()
        mark = len(s.msgs)
        for i in range(300):
            s.wait(30_000)
            s.send("A1", "B")
            s.wait(30_000)
            s.send("B1", "A")
        s.flush()
        summary(s, f"V2-2 under v3: B forgot, clock {name}", since=mark)


def number_limit():
    s = Sim("num_limit", 670, rule6="v3")
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.clock("A1", (sessions.NUM_LIMIT - 5) * 1000 - s.t)    # A's clock reads 2^62 - 5 s
    s.setup("A1", "B1")
    s.wait(MIN)
    s.flush()
    res = [r.split()[4] for r in s.h.out if r.split()[2] == "RECV" and r.split()[1] == "B1"][-1:]
    s.clock("A1", 0)                                    # A's clock is right again
    s.setup("A1", "B1")
    s.wait(MIN)
    s.flush()
    res2 = [r.split()[4] for r in s.h.out if r.split()[2] == "RECV" and r.split()[1] == "B1"][-1:]
    print(f"  a setup numbered 2^62 - 5: {res}; A's next one, with its clock right again: {res2}; "
          f"A's next number with B is at least {s.h.devices['A1'].max_num[(s.h.devices['B1'].account, s.h.devices['B1'].device_id)] + 1}")


def late_first_after_left():
    """A starts X (its only copy 5 days in transit) and writes in it; B starts Y, A answers; A
    starts Z (a third, by a script line), so X leaves at A and goes; then X's copy reaches B."""
    for label, leaves, renew in (("orch", True, False), ("fix B", False, True), ("fix C", True, True)):
        sessions.KNOBS["v3_forgotten_leaves"], sessions.KNOBS["v3_renew_on_forget"] = leaves, renew
        s = Sim("late_after_left", 680, rule6="v3")
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.links[("A1", "B1")].delay = (5 * DAY, 5 * DAY)
        s.setup("A1", "B1")
        for _ in range(3):
            s.wait(1_000)
            s.send("A1", "B")
        s.links[("A1", "B1")].delay = (1000, 2000)
        s.wait(MIN)
        s.setup("B1", "A1")
        s.advance(s.t + 5 * MIN)
        s.send("A1", "B")
        s.advance(s.t + 5 * MIN)
        s.setup("A1", "B1")              # Z
        s.advance(s.t + 5 * MIN)
        s.send("B1", "A")
        s.advance(s.t + 5 * MIN)
        for day in range(8):
            for _ in range(20):
                s.wait(71 * MIN)
                s.send("A1", "B")
                s.wait(MIN)
                s.send("B1", "A")
            s.tick()
        s.flush()
        ev = [(e[0], e[1]) for e in s.events()]
        summary(s, f"{label}: X's late copy after X left A; events {ev}")
    sessions.KNOBS["v3_forgotten_leaves"], sessions.KNOBS["v3_renew_on_forget"] = True, False


def false_forget_fixes(seeds=(643, 644, 646, 648)):
    """late_first_by_resend's seeds with a false `forgotten`, under three readings."""
    for label, leaves, renew in (("orch: a forgotten session leaves", True, False),
                                 ("fix A: a forgotten one stays until rule 2", False, False),
                                 ("fix B: fix A, and the device that finds it renews at once", False, True),
                                 ("fix C: it leaves, and the device that finds it renews at once", True, True)):
        sessions.KNOBS["v3_forgotten_leaves"], sessions.KNOBS["v3_renew_on_forget"] = leaves, renew
        print(f"  -- {label}")
        late_first_by_resend(seeds=seeds)
    sessions.KNOBS["v3_forgotten_leaves"], sessions.KNOBS["v3_renew_on_forget"] = True, False


TESTS = [late_first_after_left, false_forget_fixes, renew_twice_while_off, exact_limit, both_ways_in_flight, late_first_setup, late_first_by_resend,
         both_renew_by_resend, superseded_v3, forgot_v3, number_limit]


def main():
    want = set(sys.argv[1:])
    for f in TESTS:
        if want and f.__name__ not in want:
            continue
        t0 = time.time()
        print(f.__name__, flush=True)
        f()
        print(f"  ({time.time() - t0:.1f} s)", flush=True)


if __name__ == "__main__":
    main()
