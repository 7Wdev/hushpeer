"""Tests of M1b §3.7 rules 2, 3 and 6 and of §5.9's correction, on the M1 harness.

Usage: python sessions_tests.py [name ...]

The rules are as built in sessions.py, from the spec text only. Each scenario runs the real
ratchet through harness.py, under the network model of sessions_sim.py. The `finding_*` scenarios
assert the loss that reference/QUESTIONS.md Q-SES-1 to Q-SES-4 describe: they pass while the
rules stay as written, and fail once a rule closes the loss, so that each finding stays visible.
"""

import sys
import time

import sessions
from sessions_sim import DAY, HOUR, MIN, Sim

FAILURES = 0


def check(name, cond, detail=""):
    global FAILURES
    if not cond:
        FAILURES += 1
    print(f"  {'ok  ' if cond else 'FAIL'} {name}" + (f"  ({detail})" if detail and not cond else ""))


def start(name, seed, loss=0.0, delay=(1000, 30000), answer=True):
    """A sets up a session with B, B answers once, A writes once: O is established at both."""
    s = Sim(name, seed)
    for k in s.links:
        s.links[k].delay = delay
        s.links[k].loss = loss
    s.setup("A1", "B1")
    s.wait(10 * MIN)
    if answer:
        s.send("B1", "A")
        s.wait(10 * MIN)
        s.send("A1", "B")
        s.wait(10 * MIN)
    return s


def final(s, n=5):
    """Both write n times with a clean network: is every message opened again, at both ends?"""
    for k in s.links:
        s.links[k].loss = 0.0
        s.links[k].up = True
        s.links[k].delay = (1000, 2000)
    mark = len(s.msgs)
    for _ in range(n):
        s.wait(MIN)
        s.send("A1", "B")
        s.wait(MIN)
        s.flush()
        s.send("B1", "A")
        s.wait(MIN)
        s.flush()
    rows, lost = s.report(since=mark)
    return all(r[2] == r[0] for r in rows.values()), rows


def lost(s, since=0):
    return len(s.report(since=since)[1])


def ids(s, dev):
    return [x.session_id for x in s.h.devices[dev].sessions]


def by_id(s, dev, sid):
    for x in s.h.devices[dev].sessions:
        if x.session_id == sid:
            return x
    return None


def send_counting_renewals(s, frm, to_acc, n, gap=5_000, **kw):
    """n sends; returns the 1-based send numbers at which a renewal's setup went."""
    at = []
    for i in range(1, n + 1):
        e0 = len(s.events("renew"))
        s.wait(gap)
        s.send(frm, to_acc, **kw)
        if len(s.events("renew")) > e0:
            at.append(i)
    return at


# --- rule 2 -------------------------------------------------------------------------------------

def t_retire_after_simultaneous_start():
    s = Sim("retire_sim_start", 401)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.setup("B1", "A1")
    s.wait(MIN)
    for _ in range(4):
        s.wait(MIN)
        s.send("A1", "B")
        s.wait(MIN)
        s.send("B1", "A")
    s.flush()
    a_in, b_in = s.sending("A1", "B1"), s.sending("B1", "A1")
    check("both ends send in one session after a simultaneous start", a_in == b_in, f"{a_in} {b_in}")
    low = min(ids(s, "A1"))
    check("it is the lower id (C5)", a_in == low.hex()[:8])
    high = max(ids(s, "A1"))
    days_retired = days_deleted = None
    for day in range(1, 35):
        s.wait(DAY)
        s.tick()
        x = by_id(s, "A1", high)
        if x is not None and x.status == "retired" and days_retired is None:
            days_retired = day
        if x is None and days_deleted is None:
            days_deleted = day
    # the first tick sets session_day (Q-SES-7), so counting starts at the second
    check("the unused session is retired on the 8th counted day", days_retired == 9, days_retired)
    check("and deleted on the 31st", days_deleted == 32, days_deleted)
    check("at both ends", by_id(s, "B1", high) is None)
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_late_message_in_retired():
    s = Sim("late_in_retired", 402)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    # B sends at once in its own (initiated) session; hold one of those for 12 days
    late = s.send("B1", "A", delay=12 * DAY)
    for _ in range(4):
        s.wait(MIN)
        s.send("A1", "B")
        s.wait(MIN)
        s.send("B1", "A")
    s.wait(HOUR)
    for _ in range(11):
        s.wait(DAY)
        s.tick()
    retired = [x for x in s.h.devices["A1"].sessions if x.status == "retired"]
    check("a session is retired at A before the late message", len(retired) == 1)
    s.wait(2 * DAY)
    s.tick()
    check("the late message opens in it", ("A1", late) in s.got())
    check("and makes it established again", len(s.events("established-again")) >= 1)
    check("nothing delivered was lost", lost(s) == 0)


def t_only_session_stays():
    s = start("only_session", 403)
    s.flush()
    for _ in range(45):
        s.wait(DAY)
        s.tick()
    check("the only session is neither retired nor deleted",
          [x.status for x in s.h.devices["A1"].sessions] == ["established"]
          and [x.status for x in s.h.devices["B1"].sessions] == ["established"])
    ok, rows = final(s)
    check("and still works after 45 days", ok, rows)


class _Dev:
    name = "X"
    session_day = None


def t_day_counting():
    d = _Dev()
    t0 = 1_764_000_000_000
    check("first tick counts nothing (Q-SES-7)", sessions.count_day(d, t0) is False and d.session_day == t0)
    check("a tick within the day counts nothing", sessions.count_day(d, t0 + DAY - 1) is False)
    check("a tick a day later counts one", sessions.count_day(d, t0 + DAY) is True)
    check("a clock a year ahead counts one day", sessions.count_day(d, t0 + 366 * DAY) is True
          and sessions.count_day(d, t0 + 366 * DAY + HOUR) is False)
    check("a clock read earlier moves it back and counts nothing",
          sessions.count_day(d, t0 + 2 * DAY) is False and d.session_day == t0 + 2 * DAY)
    check("then a day after that counts", sessions.count_day(d, t0 + 3 * DAY) is True)


def t_lower_session_kept():
    """A's own setup is lost; B's is heard; A sends in B's. A's session is retired; it is deleted
    on the 31st day only if its id is higher than the one in use."""
    seen = {}
    for seed in range(404, 430):
        s = Sim("lower_kept", seed)
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.links[("A1", "B1")].up = False
        s.setup("A1", "B1")
        s.links[("A1", "B1")].up = True
        s.setup("B1", "A1")
        s.wait(MIN)
        s.flush()
        s.send("A1", "B")
        s.wait(MIN)
        s.send("B1", "A")
        s.flush()
        mine = [x for x in s.h.devices["A1"].sessions if x.mine][0]
        used = [x for x in s.h.devices["A1"].sessions if not x.mine][0]
        lower = mine.session_id < used.session_id
        if lower in seen:
            continue
        for _ in range(35):
            s.wait(DAY)
            s.tick()
        x = by_id(s, "A1", mine.session_id)
        seen[lower] = (x is not None, x.status if x else None)
        if len(seen) == 2:
            break
    check("a lower session never heard in is retired, not deleted", seen.get(True) == (True, "retired"), seen)
    check("a higher one is deleted on the 31st", seen.get(False) == (False, None), seen)


# --- rule 3 -------------------------------------------------------------------------------------

def t_third_session_leaves():
    s = Sim("third_leaves", 431)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.tick()
    for _ in range(3):
        s.setup("A1", "B1")
        s.wait(MIN)
        s.flush()
    first = ids(s, "B1")[0]
    check("B holds three sessions", len(ids(s, "B1")) == 3)
    check("the one heard in longest ago leaves at B", by_id(s, "B1", first).leaving)
    a = s.h.devices["A1"].sessions
    check("at A (never heard in), the oldest leaves, not the newest", a[0].leaving and not a[2].leaving)
    gone_at = None
    for day in range(1, 7):
        s.wait(DAY)
        s.tick()
        if by_id(s, "B1", first) is None and gone_at is None:
            gone_at = day
    check("the leaving one is deleted at the 4th tick that counts", gone_at == 4, gone_at)
    check("two remain", len(ids(s, "B1")) == 2)


def t_leaving_chosen_again():
    s = Sim("leaving_again", 432)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.flush()
    late = s.send("A1", "B", delay=HOUR)      # in the first session, late
    s.setup("A1", "B1")
    s.wait(MIN)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.wait(2 * MIN)
    first = ids(s, "B1")[0]
    check("the first session leaves at B", by_id(s, "B1", first).leaving)
    s.wait(HOUR)
    check("a late message opens in it", ("B1", late) in s.got())
    check("then it stays and another one leaves",
          not by_id(s, "B1", first).leaving and sum(x.leaving for x in s.h.devices["B1"].sessions) == 1)


def t_fourth_deletes_leaving():
    s = Sim("fourth", 433)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    for _ in range(4):
        s.setup("A1", "B1")
        s.wait(MIN)
        s.flush()
    check("a fourth session deletes the leaving one at once",
          len(ids(s, "B1")) == 3 and len(s.events("delete-fourth")) == 2)


# --- rule 6 -------------------------------------------------------------------------------------

def t_due_at_1000():
    s = start("due_1000", 434)
    s.flush()
    at = send_counting_renewals(s, "A1", "B", 1001)
    # O's chain at A already holds one envelope (start's last send)
    check("the 1 000th envelope of the chain is the last; the next goes in a new session", at == [1000], at)
    s.flush()
    new = s.h.devices["A1"].sessions[-1]
    rb = by_id(s, "B1", new.session_id)
    check("a renewal at both ends", new.renewal and rb is not None and rb.renewal)
    check("nothing lost", lost(s) == 0)


def t_only_reads():
    s = start("only_reads", 435, delay=(1000, 30000))
    at = send_counting_renewals(s, "A1", "B", 3200, gap=10_000)
    s.flush()
    # the renewal's F (inside its setup) is the first envelope of the new chain
    check("B only reads: setups after 1 000, then every 2 000", at == [1000, 2999], at)
    check("nothing delivered was lost", lost(s) == 0)
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_only_reads_loss():
    s = start("only_reads_loss", 436, delay=(1000, 30000))
    for k in s.links:
        s.links[k].loss = 0.2
    send_counting_renewals(s, "A1", "B", 3200, gap=10_000)
    s.flush()
    check("20% loss, B only reads: nothing delivered was lost", lost(s) == 0, lost(s))
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_writes_gets_nothing():
    s = start("writes_gets_nothing", 437)
    s.flush()
    s.links[("A1", "B1")].up = False
    at_a, at_b = [], []
    for i in range(1, 1201):
        e0 = [e[0] for e in s.events("renew")]
        s.wait(5_000)
        s.send("A1", "B")
        s.send("B1", "A")
        e1 = [e[0] for e in s.events("renew")][len(e0):]
        if "A1" in e1:
            at_a.append(i)
        if "B1" in e1:
            at_b.append(i)
    # each chain ends once more at the start (each read the other's last message before the cut)
    check("A renews 1 000 envelopes on, although B's messages open in it (no answer)",
          len(at_a) >= 1 and 1000 <= at_a[0] <= 1010, at_a)
    check("B renews too (its chain never ends either)", len(at_b) >= 1 and 1000 <= at_b[0] <= 1010, at_b)
    s.links[("A1", "B1")].up = True
    for _ in range(20):
        s.wait(5_000)
        s.send("A1", "B")
        s.send("B1", "A")
    s.flush()
    check("nothing delivered was lost", lost(s) == 0, lost(s))
    ok, rows = final(s)
    check("both ends agree again", ok and s.sending("A1", "B1") == s.sending("B1", "A1"), rows)


def t_answer_in_old_goes_back():
    s = start("answer_in_old", 438)
    s.flush()
    for _ in range(999):
        s.wait(5_000)
        s.send("A1", "B")
    s.flush()
    old = s.sending("A1", "B1")
    s.links[("A1", "B1")].up = False
    s.send("A1", "B")                       # the renewal; its setup is lost
    new = s.sending("A1", "B1")
    s.links[("A1", "B1")].up = True
    check("A sends in the new session", new != old)
    s.wait(MIN)
    s.send("B1", "A")                       # B never saw the setup: answers in O
    s.flush()
    check("an answer in the old session: A goes back", s.sending("A1", "B1") == old)
    O = [x for x in s.h.devices["A1"].sessions if x.session_id.hex()[:8] == old][0]
    at = send_counting_renewals(s, "A1", "B", 1001)
    # B's answer ended O's chain (PN = 1 000, Ns = 0): 1 000 more go in O, the 1 001st renews
    check("back in O up to PN + Ns = 2 000", at == [1001] and O.st.ec["PN"] + O.st.ec["Ns"] == 2000,
          (at, O.st.ec["PN"], O.st.ec["Ns"]))
    s.flush()
    check("nothing delivered was lost", lost(s) == 0, lost(s))


def t_newer_prekey():
    s = start("newer_prekey", 439)
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(1005):
        s.wait(5_000)
        s.send("A1", "B")
    N = s.h.devices["A1"].sessions[-1]
    check("the renewal names prekey 7", N.spk_gen == 0)
    s.prekey("B1", 8, 0x37)
    s.prekey_delete("B1", 7)
    s.links[("A1", "B1")].up = True      # B is in reach again; the replacing setup gets through
    e0 = len(s.events("renew"))
    s.wait(5_000)
    s.send("A1", "B")
    check("a newer prekey record: the next envelope goes in a new session",
          len(s.events("renew")) == e0 + 1 and s.h.devices["A1"].sessions[-1].spk_gen == 1)
    for _ in range(5):
        s.wait(5_000)
        s.send("A1", "B")
    s.flush()
    check("the envelopes in it open (newer prekey)", lost(s) == 0, lost(s))


def t_both_renew_random():
    for seed in (440, 441):
        s = start(f"both_renew_{seed}", seed)
        for k in s.links:
            s.links[k].delay = (int(1.5 * HOUR), int(2.5 * HOUR))
        for _ in range(1050):
            s.wait(5_000)
            s.send("A1", "B")
            s.send("B1", "A")
        for k in s.links:
            s.links[k].delay = (5_000, 90_000)
        for i in range(300):
            s.wait(5_000 + (i * 7919) % 115_000)
            s.send("A1" if i % 3 else "B1", "B" if i % 3 else "A")
        s.flush()
        renews = {e[0] for e in s.events("renew")}
        check(f"seed {seed}: both ends renewed", renews == {"A1", "B1"}, renews)
        check(f"seed {seed}: nothing delivered was lost", lost(s) == 0, lost(s))
        ok, rows = final(s)
        check(f"seed {seed}: both ends agree again", ok and s.sending("A1", "B1") == s.sending("B1", "A1"), rows)


def t_finding_loss_chat():
    """Q-SES-2 under plain loss: a 19-fragment setup rarely gets through 30% loss at once; the peer
    answers in the old session, both go back, and neither renewal's setup is sent again."""
    s = start("loss_chat", 442, loss=0.3, delay=(1000, 60_000))
    for burst in range(3):
        frm, to = ("A1", "B") if burst % 2 == 0 else ("B1", "A")
        for _ in range(1100):
            s.wait(3_000)
            s.send(frm, to)
        for i in range(60):
            s.wait(20_000)
            s.send("A1" if i % 2 else "B1", "B" if i % 2 else "A")
        s.tick()
    s.flush()
    held = {}
    for r in s.h.out:
        w = r.split()
        if w[2] == "RECV":
            held[(int(w[3]), w[1])] = w[4]
    lst = s.report()[1]
    check("Q-SES-2: 30% loss, one-way bursts past 1 000: what was sent in the renewals is held, then lost",
          len(lst) == 147 and all(held.get((ref, to)) == "held" for _, _, to, ref in lst), len(lst))
    check("both renewals stay initiated: their setups never went again",
          [x.status for x in s.h.devices["A1"].sessions if x.renewal] == ["initiated"]
          and [x.status for x in s.h.devices["B1"].sessions if x.renewal] == ["initiated"])
    ok, rows = final(s)
    check("the chat goes on in the old session", ok, rows)


def t_delay_chat():
    s = start("delay_chat", 443, delay=(MIN, 2 * DAY))
    for day in range(8):
        for i in range(150):
            s.wait(5 * MIN)
            s.send("A1" if i % 3 else "B1", "B" if i % 3 else "A")
        s.tick()
    s.flush()
    s.tick()
    check("delays up to 2 days, daily ticks: nothing delivered was lost", lost(s) == 0, lost(s))
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_rest_weeks():
    bad = []
    for k in range(0, 100, 5):
        for ticks in (True, False):
            s = Sim("rest", 500 + k)
            for kk in s.links:
                s.links[kk].delay = (1000, 20000)
            s.setup("A1", "B1")
            s.wait(MIN)
            s.flush()
            for i in range(k):
                s.wait(15_000)
                s.send("A1" if i % 3 else "B1", "B" if i % 3 else "A")
            s.flush()
            s.days(40, ticks=ticks)
            s.tick()
            ok, _ = final(s, 6)
            if not ok:
                bad.append((k, ticks))
    check("40 days of rest at 20 points of the key exchange, with and without ticks (§5.9)", not bad, bad)


# --- findings (Q-SES-1 to Q-SES-4): these assert the loss as the rules stand --------------------

def t_finding_first_answer_after_long_chain():
    s = Sim("first_answer_after_long_chain", 450)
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
    s.flush()
    n = lost(s, since=mark)
    check("Q-SES-1: after a first chain of 2 000, the next one's 50 envelopes don't open", n == 50, n)


def t_finding_renewal_setup_lost_then_back():
    s = start("renewal_setup_lost_then_back", 451)
    for _ in range(999):
        s.wait(5_000)
        s.send("A1", "B")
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
    s.days(4)
    n = lost(s)
    check("Q-SES-2: back in the old session, 5 envelopes held for the new one are lost", n == 5, n)


def t_finding_both_renew_lockstep_delayed():
    s = start("both_renew_lockstep_delayed", 452)
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    for _ in range(1100):
        s.wait(5_000)
        s.send("A1", "B")
        s.send("B1", "A")
    for k in s.links:
        s.links[k].delay = (30_000, 30_000)
    mark = len(s.msgs)
    for _ in range(1100):
        s.wait(60_000)
        s.send("A1", "B")
        s.send("B1", "A")
    s.flush()
    rows, lst = s.report(since=mark)
    each = sorted(r[3] for r in rows.values())
    check("Q-SES-3: both renew, a late message, a fourth session: ~1 000 lost each way",
          each[0] >= 900 and len(s.events("delete-fourth")) >= 2, (rows, len(s.events("delete-fourth"))))


def t_finding_held_overflow_at_renewal():
    s = Sim("held_overflow_at_renewal", 453)
    for k in s.links:
        s.links[k].delay = (100, 200)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.send("B1", "A")
    s.wait(MIN)
    for _ in range(1000):
        s.wait(300)
        s.send("A1", "B")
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
    n = lost(s)
    check("Q-SES-4: 1 500 envelopes before the setup's re-send: the 1 000 held are not enough", n == 501, n)


TESTS = [(n[2:], f) for n, f in sorted(globals().items()) if n.startswith("t_")]


def main():
    want = set(sys.argv[1:])
    for name, f in TESTS:
        if want and name not in want:
            continue
        t0 = time.time()
        print(f"{name}")
        f()
        print(f"  ({time.time() - t0:.1f} s)", flush=True)
    print(f"FAILURES {FAILURES}")
    sys.exit(1 if FAILURES else 0)


if __name__ == "__main__":
    main()
