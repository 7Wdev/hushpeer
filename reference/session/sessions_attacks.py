"""Attacks on M1b §3.7 as written (66c37f1 with the review ce16955), on the M1 harness.

Usage: python sessions_attacks.py [name ...]

Measurements, not assertions: each prints messages delivered but never opened ("lost"), new
sessions, setup copies, sessions held and which session each end sends in. The scenarios are the
ones that found losses in the earlier versions of the rules (QUESTIONS.md Q-SES-1 to -4, V2-1,
V2-2, V3-1), the late first setup, orch's two of the review, and random runs.
"""

import random
import sys
import time

import sessions
from sessions_sim import DAY, HOUR, MIN, Sim

FRAGS = 19


def start(name, seed, delay=(1000, 30000)):
    s = Sim(name, seed)
    for k in s.links:
        s.links[k].delay = delay
    s.setup("A1", "B1")
    s.wait(10 * MIN)
    s.send("B1", "A")
    s.wait(10 * MIN)
    s.send("A1", "B")
    s.wait(10 * MIN)
    return s


def chat(s, n=10, gap=MIN):
    for k in s.links:
        s.links[k].loss = 0.0
        s.links[k].up = True
        s.links[k].delay = (1000, 2000)
    for _ in range(n):
        s.wait(gap)
        s.send("A1", "B")
        s.wait(gap)
        s.send("B1", "A")
    s.flush()


def summary(s, title, since=0, quiet=False):
    rows, lost = s.report(since=since)
    news = {}
    for e in s.events("renew"):
        news[e[0]] = news.get(e[0], 0) + 1
    copies = {}
    for e in s.events("copy"):
        copies[e[0]] = copies.get(e[0], 0) + 1
    agree = s.sending("A1", "B1") == s.sending("B1", "A1")
    if not quiet:
        print(f"  {title}: lost {len(lost)}; (sent, delivered, opened, lost) {rows}")
        print(f"      new sessions {news}, copies {copies}; A sends in {s.sending('A1', 'B1')}, "
              f"B in {s.sending('B1', 'A1')} (agree {agree}); A holds {len(s.h.devices['A1'].sessions)}, "
              f"B {len(s.h.devices['B1'].sessions)}")
    return len(lost)


def send_until(s, frm, to, cond, gap=1_000, most=5000):
    for i in range(most):
        if cond():
            return i
        s.wait(gap)
        s.send(frm, to)
    return None


def in_use(s, dev):
    D = s.h.devices[dev]
    P = [d for d in s.h.devices.values() if d is not D][0]
    return s.h.active_session(D, (P.account, P.device_id))


# --- the old findings ------------------------------------------------------------------------

def q_ses_1():
    """Q-SES-1: a first chain of 1 999 unread, B answers, A's next chain."""
    s = Sim("q_ses_1", 450)
    s.setup("A1", "B1")
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(1999):
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    s.send("B1", "A")
    s.flush()
    s.links[("A1", "B1")].up = False
    s.send("A1", "B")
    s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    mark = len(s.msgs)
    for _ in range(50):
        s.send("A1", "B")
    s.wait(11 * MIN)
    s.send("A1", "B")
    s.flush()
    summary(s, "Q-SES-1: after a first chain of 2 000, the next 50 and one 11 min later", since=mark)


def q_ses_2():
    """Q-SES-2: A's renewal setup lost (link down for 3 envelopes), B answers in the old one; A
    writes again 11 min later, or only after 4 days of rest (ticks daily)."""
    for label, rest in (("A writes again 11 min later", None), ("A writes again after 4 days", 4)):
        s = start("q_ses_2", 451)
        send_until(s, "A1", "B", lambda: sessions.due(in_use(s, "A1")), gap=5_000)
        s.flush()
        s.links[("A1", "B1")].up = False
        for _ in range(3):
            s.wait(5_000)
            s.send("A1", "B")
        s.links[("A1", "B1")].up = True
        for _ in range(5):
            s.wait(5_000)
            s.send("A1", "B")
        s.wait(MIN)
        s.flush()
        s.send("B1", "A")
        s.flush()
        for _ in range(5):
            s.wait(5_000)
            s.send("A1", "B")
        s.flush()
        if rest:
            s.days(rest)
        else:
            s.wait(11 * MIN)
        s.send("A1", "B")
        s.flush()
        summary(s, f"Q-SES-2: the renewal's setup lost, B answers in the old one; {label}")


def q_ses_2_loss():
    """Q-SES-2 under plain loss: 30%, one-way bursts past 2 000."""
    for seed in (442, 443, 444):
        s = start("q_ses_2_loss", seed, delay=(1000, 60_000))
        for k in s.links:
            s.links[k].loss = 0.3
        for burst in range(3):
            frm, to = ("A1", "B") if burst % 2 == 0 else ("B1", "A")
            for _ in range(2100):
                s.wait(3_000)
                s.send(frm, to)
            for i in range(60):
                s.wait(20_000)
                s.send("A1" if i % 2 else "B1", "B" if i % 2 else "A")
            s.tick()
        s.flush()
        chat(s, 5)
        summary(s, f"Q-SES-2 under 30% loss, bursts of 2 100 (seed {seed})")


def q_ses_3():
    """Q-SES-3: both renew in lockstep with a 2 h delay, then 30 s."""
    s = start("q_ses_3", 452)
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    for _ in range(2100):
        s.wait(5_000)
        s.send("A1", "B")
        s.send("B1", "A")
    for k in s.links:
        s.links[k].delay = (30_000, 30_000)
    mark = len(s.msgs)
    swaps, prev = 0, None
    for _ in range(1100):
        s.wait(60_000)
        s.send("A1", "B")
        s.send("B1", "A")
        cur = (s.sending("A1", "B1"), s.sending("B1", "A1"))
        if prev is not None and cur != prev:
            swaps += 1
        prev = cur
    s.flush()
    summary(s, f"Q-SES-3: both renew, 2 h delay, then 30 s (the sessions in use changed {swaps} times)", since=mark)


def q_ses_4():
    """Q-SES-4: the renewal's setup lost, 1 500 envelopes before a copy gets through."""
    s = Sim("q_ses_4", 453)
    for k in s.links:
        s.links[k].delay = (100, 200)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.send("B1", "A")
    s.wait(MIN)
    send_until(s, "A1", "B", lambda: sessions.due(in_use(s, "A1")), gap=300)
    s.flush()
    s.links[("A1", "B1")].up = False
    s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    for _ in range(1500):
        s.wait(300)
        s.send("A1", "B")
    s.wait(10 * MIN)
    s.send("A1", "B")
    s.flush()
    summary(s, "Q-SES-4: the renewal's setup lost, 1 500 more envelopes")


def q_ses_4_copies_lost():
    """Q-SES-4 made hard: the renewal's setup and every copy up to the 1 024th are lost (the
    fragments only), the envelopes arrive. Then the copies of a second renewal too."""
    s = Sim("q_ses_4_copies", 454)
    for k in s.links:
        s.links[k].delay = (100, 200)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.send("B1", "A")
    s.wait(MIN)
    s.flush()
    s.links[("A1", "B1")].frag_up = False
    for _ in range(2 * 2000 + 200):
        s.wait(300)
        s.send("A1", "B")
    s.links[("A1", "B1")].frag_up = True
    s.wait(HOUR)
    s.send("A1", "B")
    s.wait(DAY)
    s.send("A1", "B")
    s.flush()
    held = sum(1 for r in s.h.out if r.split()[2] == "RECV" and r.split()[4] == "HoldFull")
    summary(s, f"Q-SES-4 hard: every fragment lost for 4 200 envelopes, then a copy by time ({held} HoldFull)")


# --- the losses of v2 ------------------------------------------------------------------------

def v2_1():
    """V2-1: B's renewal superseded by A's before its setup got through."""
    s = start("v2_1", 470)
    s.flush()
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    send_until(s, "B1", "A", lambda: sessions.due(in_use(s, "B1")))
    send_until(s, "A1", "B", lambda: sessions.due(in_use(s, "A1")))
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
    s.send("A1", "B")
    s.links[("B1", "A1")].delay = (1000, 2000)
    s.flush()
    chat(s, 5, gap=11 * MIN)
    s.days(4)
    summary(s, "V2-1: B's renewal superseded before its setup got through")


def v2_2():
    """V2-2: B forgot; its clock right, a year ahead before, or set back 30 days."""
    for name, before, after in (("correct clock", 0, 0), ("a year ahead before", 365 * DAY, 0),
                                ("set back 30 days", 0, -30 * DAY)):
        s = Sim("v2_2", 460)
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
        for _ in range(300):
            s.wait(30_000)
            s.send("A1", "B")
            s.wait(30_000)
            s.send("B1", "A")
        s.flush()
        summary(s, f"V2-2: B forgot, clock {name}", since=mark)


# --- the late first setup --------------------------------------------------------------------

def late_first_by_resend(loss=0.3, seeds=range(640, 650), days=8):
    """A simultaneous start under loss: A's first setup gets through only by copies, after B's
    is answered; its known is 0, so B's looks forgotten."""
    total = 0
    for seed in seeds:
        s = Sim("late_by_resend", seed)
        for k in s.links:
            s.links[k].delay = (1000, 30000)
            s.links[k].loss = loss
        s.setup("A1", "B1")
        s.setup("B1", "A1")
        for _ in range(days):
            for i in range(144):
                s.wait(10 * MIN)
                s.send("A1" if i % 2 else "B1", "B" if i % 2 else "A")
            s.tick()
        s.flush()
        chat(s, 5)
        ev = [(e[0], e[1]) for e in s.events() if e[1] in ("forgotten", "leave-forgotten", "delete-left")]
        total += summary(s, f"simultaneous start, {int(loss * 100)}% loss, {days} days (seed {seed}); {ev}")
    print(f"  total lost {total}")


def late_first_after_left():
    """A starts X (its only copy 5 days on its way) and writes in it; B starts Y, A answers; A
    starts Z by a script line; X's copy then reaches B."""
    s = Sim("late_after_left", 680)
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
    s.setup("A1", "B1")
    s.advance(s.t + 5 * MIN)
    s.send("B1", "A")
    s.advance(s.t + 5 * MIN)
    for _ in range(8):
        for _ in range(20):
            s.wait(71 * MIN)
            s.send("A1", "B")
            s.wait(MIN)
            s.send("B1", "A")
        s.tick()
    s.flush()
    summary(s, f"X's late copy after X left A; events {[(e[0], e[1]) for e in s.events() if e[1] != 'copy']}")


def only_reads_lossy_late():
    """orch (review): B mostly reads, 70% loss from B to A, a late setup. Y (B's) is in use at both
    ends; X, A's first, reaches B late (by its first copy) with known 0, so Y looks forgotten at B
    and B renews with its next envelope. B writes every `every`; A every 10 min; a tick a day; 10
    days."""
    for every in (8 * HOUR, DAY, None):
        for seed in (700, 701):
            s = Sim("reads_lossy_late", seed)
            for k in s.links:
                s.links[k].delay = (1000, 30000)
            s.links[("A1", "B1")].delay = (2 * HOUR, 2 * HOUR)
            s.setup("A1", "B1")                  # X: 2 h late
            for _ in range(3):
                s.wait(MIN)
                s.send("A1", "B")
            s.links[("A1", "B1")].delay = (1000, 30000)
            s.wait(MIN)
            s.setup("B1", "A1")                  # Y
            s.wait(MIN)
            s.links[("B1", "A1")].loss = 0.7      # from here on; Y's setup is through
            s.wait(9 * MIN)
            s.send("A1", "B")                    # A answers in Y, with a copy of X: X reaches B
            s.wait(10 * MIN)
            s.send("B1", "A")                    # B's renewal (rule 7)
            last_b = s.t
            for _ in range(10):
                for _ in range(144):
                    s.wait(10 * MIN)
                    s.send("A1", "B")
                    if every and s.t - last_b >= every:
                        s.send("B1", "A")
                        last_b = s.t
                s.tick()
            s.flush()
            ev = sorted({e[1] for e in s.events() if e[1] != "copy"})
            summary(s, f"B writes every {every // HOUR if every else '-'} h, 70% loss B->A, X late (seed {seed}); {ev}")


def objects_never_completed():
    """orch (review): 64 objects that are never completed take the fragment store; what of a
    setup that comes then, and its copies?"""
    s = Sim("objects_64", 710, devices=("A1", "A2", "B1"))
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.tick()
    # 64 setups of A2 to B1, each missing its last fragment
    s.links[("A2", "B1")].up = False
    for _ in range(64):
        n0 = len(s.h.refs)
        s.setup("A2", "B1")
        for r in range(n0, n0 + FRAGS - 1):
            s._line(f"{s.t} deliver {r} B1")
    full = len(s.h.devices["B1"].fragments)
    s.setup("A1", "B1")                      # comes while the 64 are taken
    s.wait(MIN)
    for _ in range(40):
        s.wait(2 * MIN)
        s.send("A1", "B")
    hf = sum(1 for r in s.h.out if r.split()[2] == "RECV" and r.split()[1] == "B1" and r.split()[4] == "HoldFull")
    print(f"  B holds {full} incomplete objects; A1's setup and envelopes: {hf} HoldFull, B holds "
          f"{len([x for x in s.h.devices['B1'].sessions if x.peer[1] == s.h.devices['A1'].device_id])} sessions with A1")
    for _ in range(4):
        s.wait(DAY)
        s.tick()
        s.send("A1", "B")
    s.flush()
    rows, lost = s.report()
    print(f"  after the 72 h: B holds {len(s.h.devices['B1'].fragments)} objects, "
          f"{len([x for x in s.h.devices['B1'].sessions if x.peer[1] == s.h.devices['A1'].device_id])} sessions with A1; "
          f"lost {len(lost)}: {rows}")


# --- the five: random runs -------------------------------------------------------------------

def random_runs(n=60, first=0):
    """Runs over 2 to 4 days: loss up to 40%, delays up to 20 h, extra setups, a peer that forgets,
    a clock that jumps. Prints each run that lost something."""
    bad = 0
    for run in range(first, first + n):
        r = random.Random(9000 + run)
        s = Sim("random", 9000 + run, net_seed=run)
        for k in s.links:
            s.links[k].loss = r.choice((0, 0.1, 0.2, 0.3, 0.4))
            hi = r.choice((30_000, HOUR, 6 * HOUR, 20 * HOUR))
            s.links[k].delay = (1000, hi)
        s.setup("A1", "B1")
        if r.random() < 0.5:
            s.setup("B1", "A1")
        days = r.choice((2, 3, 4))
        plan = []
        for day in range(days):
            for i in range(r.choice((48, 144, 400))):
                s.wait(r.choice((MIN, 5 * MIN, 10 * MIN)))
                frm = r.choice(("A1", "B1", "A1"))
                s.send(frm, "B" if frm == "A1" else "A")
                x = r.random()
                if x < 0.002:
                    who = r.choice(("A1", "B1"))
                    s.setup(who, "B1" if who == "A1" else "A1")
                    plan.append(("setup", who, day, i))
                elif x < 0.0025:
                    who = r.choice(("A1", "B1"))
                    s.forget(who)
                    s.setup(who, "B1" if who == "A1" else "A1")
                    plan.append(("forget", who, day, i))
            s.tick()
        s.flush()
        links = [(a, b, l.loss, l.delay[1] // MIN) for (a, b), l in s.links.items()]
        chat(s, 48, gap=15 * MIN)        # a day without loss, so that copies due get through
        s.tick()
        _, lost = s.report()
        gone = s.h.forgotten_ids
        by_forget = [x for x in lost if s.h.ref_session.get(x[3]) in gone.get(x[2], set())]
        other = len(lost) - len(by_forget)
        if other:
            bad += 1
        if lost:
            print(f"  run {run}: lost {len(lost)}, of them {len(by_forget)} sent in a session the receiver "
                  f"forgot; plan {plan}; links (loss, max delay min) {links}")
            if other:
                summary(s, f"run {run}")
    print(f"  {bad} of {n} runs lost something not sent in a forgotten session")


TESTS = [q_ses_1, q_ses_2, q_ses_2_loss, q_ses_3, q_ses_4, q_ses_4_copies_lost, v2_1, v2_2, late_first_by_resend,
         late_first_after_left, only_reads_lossy_late, objects_never_completed, random_runs]


def main():
    want = set(sys.argv[1:])
    for f in TESTS:
        if want and f.__name__ not in want:
            continue
        t0 = time.time()
        print(f.__name__, flush=True)
        f()
        print(f"  ({time.time() - t0:.1f} s)", flush=True)



# --- orch's proposals for L1 and L2 (after 3065c7b): measured on and off ------------------------

def _knobs(on):
    sessions.KNOBS["copy_by_itself"] = sessions.KNOBS["object_age_from_last_new"] = on


def gone_for_good():
    """The cost: B is gone for good from the start (A's setup is never answered). A writes a burst,
    then nothing for 10 days, ticking every `tick`. How many copies go, and when the last one?"""
    for burst in (1, 300, 2100, 8100):
        for tick in (DAY, HOUR, 10 * MIN):
            row = []
            for on in (False, True):
                _knobs(on)
                s = Sim("gone", 720)
                s.links[("A1", "B1")].up = False
                s.links[("B1", "A1")].up = False
                s.setup("A1", "B1")
                for _ in range(burst):
                    s.wait(1_000)
                    s.send("A1", "B")
                t_end = s.t
                last = t_end
                n0 = len(s.events("copy"))
                for _ in range(10 * DAY // tick):
                    s.wait(tick)
                    c = len(s.events("copy"))
                    s.tick()
                    if len(s.events("copy")) > c:
                        last = s.t
                after = len(s.events("copy")) - n0
                row.append(f"{'on ' if on else 'off'}: {n0} with the burst, {after} after it "
                           f"(the last {(last - t_end) / HOUR:.0f} h after), {len(L(s))} sessions")
            print(f"  burst of {burst}, tick every {tick // MIN} min: " + "; ".join(row))
    _knobs(False)


def L(s, dev="A1"):
    return s.h.devices[dev].sessions


def proposals():
    """L1's and L2's cases, and the random runs, with the proposals off and on."""
    for on in (False, True):
        _knobs(on)
        print(f" -- proposals {'on' if on else 'off'}")
        q_ses_2()
        only_reads_lossy_late()
        objects_never_completed()
    _knobs(False)


def proposals_random(n=181):
    _knobs(True)
    random_runs(n)
    _knobs(False)


TESTS += [gone_for_good, proposals, proposals_random]


if __name__ == "__main__":
    main()
