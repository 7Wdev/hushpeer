"""Attacks on rule 6 v2 (orch's proposal of 2026-12-23), on the M1 harness.

Usage: python sessions_v2.py [name ...]

Each scenario prints what it measured (messages delivered but not opened, renewals, setup copies,
which session each end sends in) under v2, and under v1 where the comparison says something.
Nothing here asserts: these are measurements for orch, to decide the rule.
"""

import sys
import time

from sessions_sim import DAY, HOUR, MIN, Sim

CONTACT_SETUP_FRAGMENTS = 19


def send_until_renew(s, frm, to, most=1100, gap=1_000):
    """Send until frm's next renewal; returns how many were sent."""
    n0 = sum(1 for e in s.events("renew") if e[0] == frm)
    for i in range(1, most + 1):
        s.wait(gap)
        s.send(frm, to)
        if sum(1 for e in s.events("renew") if e[0] == frm) > n0:
            return i
    return None


def send_until_due(s, frm, to, gap=1_000):
    """Send until frm's session in use is due (the next envelope would renew)."""
    import sessions
    D = s.h.devices[frm]
    peer = [d for d in s.h.devices.values() if d is not D][0]
    while True:
        x = s.h.active_session(D, (peer.account, peer.device_id))
        if sessions.due_v2(x):
            return
        s.wait(gap)
        s.send(frm, to)


def start(name, seed, rule6, delay=(1000, 30000)):
    s = Sim(name, seed, rule6=rule6)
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


def summary(s, title, since=0):
    rows, lost = s.report(since=since)
    renews = {}
    for e in s.events("renew"):
        renews[e[0]] = renews.get(e[0], 0) + 1
    setups = {}
    for ref, env in enumerate(s.h.refs):
        if env[1] == 3:
            frm = s.emitter.get(ref, "?")
            setups[frm] = setups.get(frm, 0) + 1
    setups = {k: round(v / CONTACT_SETUP_FRAGMENTS) for k, v in setups.items()}
    print(f"  [{s.rule6}] {title}: lost {len(lost)}; per direction (sent, delivered, opened, lost) {rows}")
    print(f"         renewals {renews}, setup copies {setups}; A sends in {s.sending('A1', 'B1')}, "
          f"B in {s.sending('B1', 'A1')}; A holds {len(s.h.devices['A1'].sessions)}, B {len(s.h.devices['B1'].sessions)}")
    return len(lost)


# --- Q-SES-1 with a re-send: does the chain after a long first one open? ------------------------

def first_answer_after_long_chain():
    for v in ("v1", "v2"):
        s = Sim("first_answer_v2", 450, rule6=v)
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
        s.send("A1", "B")              # 10 min on: v2 sends the setup again
        s.flush()
        summary(s, "Q-SES-1, then one more message 11 min later", since=mark)


# --- a peer that forgot its sessions ------------------------------------------------------------

def forgot(name, before_off, after_off):
    """B's clock offset is before_off while the first sessions are made; B then forgets its
    sessions, its clock reads after_off, and it starts again with a setup to A."""
    s = Sim(name, 460, rule6="v2")
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.clock("B1", before_off)
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    chat(s, 5)
    s.wait(HOUR)
    s.forget("B1")
    s.clock("B1", after_off)
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    mark = len(s.msgs)
    agreed_after = None
    for i in range(1200):
        s.wait(30_000)
        s.send("A1", "B")
        s.wait(30_000)
        s.send("B1", "A")
        if agreed_after is None and s.sending("A1", "B1") == s.sending("B1", "A1"):
            agreed_after = i
    s.flush()
    summary(s, f"{name} (agree after {agreed_after} rounds)", since=mark)


def forgot_correct_clock():
    forgot("forgot, correct clock", 0, 0)


def forgot_was_a_year_ahead():
    forgot("forgot, clock a year ahead before, right now", 365 * DAY, 0)


def forgot_clock_set_back():
    forgot("forgot, clock set back 30 days", 0, -30 * DAY)


# --- a late setup with a small number ----------------------------------------------------------

def superseded_before_answered():
    """B renews; its setup is lost, the envelopes after it reach A and are held. Before B's next
    re-send, A renews too (a greater number), B moves to A's session and stops re-sending its own."""
    s = start("superseded", 470, "v2")
    s.flush()
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    # both write one way until just before due, without reading each other (2 h delay)
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    send_until_due(s, "B1", "A")
    send_until_due(s, "A1", "B")
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.flush()
    s.links[("B1", "A1")].up = False
    s.send("B1", "A")                   # B's renewal: setup lost
    s.links[("B1", "A1")].up = True
    for _ in range(20):
        s.wait(1_000)
        s.send("B1", "A")               # held at A: no setup
    s.wait(5_000)
    s.links[("B1", "A1")].delay = (2 * HOUR, 2 * HOUR)     # A does not see B's new session yet
    n = send_until_renew(s, "A1", "B")  # A's renewal, later: a greater number
    s.links[("B1", "A1")].delay = (1000, 2000)
    assert n is not None
    s.flush()
    mark = len(s.msgs)
    chat(s, 5, gap=11 * MIN)
    s.days(4)
    summary(s, "B's renewal superseded by A's before its setup got through")


def late_setup_small_number():
    """A's renewal setup takes 3 h; meanwhile B renews (greater number) and both use B's. A's
    setup and the envelopes sent in A's session then arrive."""
    s = start("late_setup", 471, "v2")
    s.flush()
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    for _ in range(998):
        s.wait(1_000)
        s.send("A1", "B")
        s.send("B1", "A")
    s.flush()
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.links[("A1", "B1")].delay = (3 * HOUR, 3 * HOUR)
    s.send("A1", "B")                   # A's renewal: setup takes 3 h
    for _ in range(5):
        s.wait(1_000)
        s.send("A1", "B")
    s.links[("A1", "B1")].delay = (1000, 2000)
    s.wait(5_000)
    n = send_until_renew(s, "B1", "A")  # B's renewal, later: greater
    assert n is not None
    s.wait(MIN)
    s.flush()
    chat(s, 5)
    s.wait(4 * HOUR)
    s.flush()
    summary(s, "a late setup with a smaller number")


# --- rule 2 without the exception for a lower id ----------------------------------------------

def lower_without_exception():
    out = {}
    for seed in range(404, 424):
        s = Sim("lower_v2", seed, rule6="v2")
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.links[("A1", "B1")].up = False
        s.setup("A1", "B1")
        s.links[("A1", "B1")].up = True
        s.setup("B1", "A1")
        s.wait(MIN)
        s.flush()
        for _ in range(3):
            s.wait(11 * MIN)
            s.send("A1", "B")
            s.wait(MIN)
            s.send("B1", "A")
        s.flush()
        mine = [x for x in s.h.devices["A1"].sessions if x.mine][0]
        mine_is_greater = s.sending("A1", "B1") == mine.session_id.hex()[:8]
        if mine_is_greater in out:
            continue
        mark = len(s.msgs)
        for _ in range(35):
            s.wait(DAY)
            s.tick()
            s.send("A1", "B")
            s.send("B1", "A")
        s.flush()
        n = len(s.report(since=0)[1])
        out[mine_is_greater] = (n, len(s.h.devices["A1"].sessions), len(s.h.devices["B1"].sessions),
                                s.sending("A1", "B1") == s.sending("B1", "A1"))
        if len(out) == 2:
            break
    for k, (n, a, b, agree) in out.items():
        print(f"  [v2] simultaneous start, A's setup lost, A's session {'greater' if k else 'smaller'}: "
              f"lost {n}, A holds {a}, B holds {b} after 35 days, agree {agree}")


# --- lockstep (Q-SES-17) and the cost of the due rule ------------------------------------------

def lockstep():
    for v in ("v1", "v2"):
        s = start("lockstep", 452, v)
        for k in s.links:
            s.links[k].delay = (2 * HOUR, 2 * HOUR)
        for _ in range(1100):
            s.wait(5_000)
            s.send("A1", "B")
            s.send("B1", "A")
        for k in s.links:
            s.links[k].delay = (30_000, 30_000)
        swaps = 0
        prev = None
        for _ in range(300):
            s.wait(60_000)
            s.send("A1", "B")
            s.send("B1", "A")
            cur = (s.sending("A1", "B1"), s.sending("B1", "A1"))
            if prev is not None and cur != prev:
                swaps += 1
            prev = cur
        s.flush()
        print(f"  [{v}] lockstep after both renew: the sending sessions changed {swaps} times in 300 rounds")
        summary(s, "lockstep")


def bursts_with_answers():
    """A writes bursts of 600, B answers each with one message: how often does each rule renew?"""
    for v in ("v1", "v2"):
        s = start("bursts", 480, v)
        s.flush()
        for _ in range(10):
            for _ in range(600):
                s.wait(2_000)
                s.send("A1", "B")
            s.flush()
            s.send("B1", "A")
            s.flush()
        summary(s, "10 bursts of 600, each answered once")


def only_reads_cost():
    for v in ("v1", "v2"):
        s = start("only_reads_cost", 481, v)
        s.flush()
        for _ in range(4000):
            s.wait(10_000)
            s.send("A1", "B")
        s.flush()
        summary(s, "B only reads, 4 000 envelopes at 10 s")
        s2 = start("only_reads_slow", 482, v)
        s2.flush()
        for _ in range(48):
            s2.wait(HOUR)
            s2.send("A1", "B")
        s2.flush()
        summary(s2, "B only reads, 48 envelopes, one an hour")


TESTS = [first_answer_after_long_chain, forgot_correct_clock, forgot_was_a_year_ahead, forgot_clock_set_back,
         superseded_before_answered, late_setup_small_number, lower_without_exception, lockstep,
         bursts_with_answers, only_reads_cost]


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
