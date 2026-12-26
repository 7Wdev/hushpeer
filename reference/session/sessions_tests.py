"""Tests of M1b §3.7 (rules 1-7), §6.4's correction and §7.1's Setup, on the M1 harness.

Usage: python sessions_tests.py [name ...]

The rules are as built in sessions.py, from the spec text of 66c37f1 only. Each scenario runs the
real ratchet through harness.py, under the network model of sessions_sim.py. A check states what
the text says, or that nothing that arrived was lost.
"""

import sys
import time

import harness
import sessions
from prims import u64
from sessions_sim import ACC, DAY, HOUR, MIN, Sim

FAILURES = 0


def check(name, cond, detail=""):
    global FAILURES
    if not cond:
        FAILURES += 1
    print(f"  {'ok  ' if cond else 'FAIL'} {name}" + (f"  ({detail})" if detail and not cond else ""))


def start(name, seed, loss=0.0, delay=(1000, 30000), answer=True):
    """A sets up a session with B, B answers once, A writes once."""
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
    """Both write n times on a clean network: is every message opened, and do both ends agree?"""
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
    rows, _ = s.report(since=mark)
    return all(r[2] == r[0] for r in rows.values()) and s.sending("A1", "B1") == s.sending("B1", "A1"), rows


def lost(s, since=0):
    return len(s.report(since=since)[1])


def L(s, dev):
    return s.h.devices[dev].sessions


def by_id(s, dev, sid):
    for x in L(s, dev):
        if x.session_id == sid:
            return x
    return None


def renewals_at(s, frm, to_acc, n, gap=5_000):
    """n sends; the 1-based send numbers at which frm started a new session."""
    at = []
    for i in range(1, n + 1):
        e0 = sum(1 for e in s.events("renew") if e[0] == frm)
        s.wait(gap)
        s.send(frm, to_acc)
        if sum(1 for e in s.events("renew") if e[0] == frm) > e0:
            at.append(i)
    return at


def copies_at(s, frm, to_acc, n, gap):
    """n sends; the 1-based send numbers that carried a copy of a setup."""
    at = []
    for i in range(1, n + 1):
        c0 = len(s.events("copy"))
        s.wait(gap)
        s.send(frm, to_acc)
        if len(s.events("copy")) > c0:
            at.append(i)
    return at


# --- rule 1 and §7.1 ---------------------------------------------------------------------------

def t_numbers():
    s = Sim("numbers", 501)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    t1 = s.t
    s.flush()
    a = L(s, "A1")[0]
    check("the first number is now in seconds, known 0", (a.number, a.known) == (t1 // 1000, 0), (a.number, a.known))
    b = L(s, "B1")[0]
    check("B reads the number and known from F", (b.number, b.known) == (a.number, 0))
    s.setup("A1", "B1")
    t2 = s.t
    s.flush()
    a2 = max(L(s, "A1"), key=sessions.key)
    check("the next is max(highest + 1, now), known the one before",
          a2.number == max(a.number + 1, t2 // 1000) and a2.known == a.number, (a2.number - a.number, a2.known))
    s.setup("B1", "A1")              # B counts from every number it had with A, the peer's too
    s.flush()
    b3 = max(L(s, "B1"), key=sessions.key)
    check("B's own next number is above the peer's", b3.mine and b3.number > a2.number and b3.known == a2.number)
    check("both send in the greatest", s.sending("A1", "B1") == s.sending("B1", "A1") == b3.session_id.hex()[:8])


def t_simultaneous_start():
    s = Sim("simultaneous", 502)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.setup("B1", "A1")
    for _ in range(4):
        s.wait(MIN)
        s.send("A1", "B")
        s.wait(MIN)
        s.send("B1", "A")
    s.flush()
    xs = L(s, "A1")
    g = max(xs, key=sessions.key)
    check("equal numbers: the greater id is used at both ends",
          xs[0].number == xs[1].number and s.sending("A1", "B1") == s.sending("B1", "A1") == g.session_id.hex()[:8])
    check("nothing lost", lost(s) == 0)


def t_setup_dm():
    p = harness.parse_setup_dm
    ok = b"\x04\x00" + u64(5) + u64(4)
    check("a valid Setup", p(ok, False) == (5, 4, None))
    check("number 0 is rejected", p(b"\x04\x00" + u64(0) + u64(0), False) is None)
    check("number 2^62 is rejected", p(b"\x04\x00" + u64(1 << 62) + u64(0), False) is None)
    check("2^62 - 1 is accepted", p(b"\x04\x00" + u64((1 << 62) - 1) + u64(0), False) is not None)
    check("known = number is rejected", p(b"\x04\x00" + u64(5) + u64(5), False) is None)
    check("trailing bytes that are no content are rejected", p(ok + b"\x00", False) is None)
    check("a short body is rejected", p(ok[:-1], False) is None)
    check("bit 2 (forward) is rejected", p(b"\x04\x04" + u64(5) + u64(4), False) is None)
    c = harness.content_text(1, [], b"hi")
    check("content from a contact needs self_sync 0", p(ok + c, False) == (5, 4, c) and p(ok + c, True) is None)


def t_number_limit():
    s = Sim("number_limit", 503)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.clock("A1", (sessions.SESSION_NUMBER_LIMIT - 3) * 1000 - s.t - 1)
    s.setup("A1", "B1")                       # all within one second of A's clock
    n0 = len(s.h.refs)
    for _ in range(4):
        s.setup("A1", "B1")
    s.flush()
    check("a setup numbered 2^62 - 3 is accepted at B", min(x.number for x in L(s, "B1")) == (1 << 62) - 3,
          [x.number - (1 << 62) for x in L(s, "B1")])
    nums = sorted(x.number - (1 << 62) for x in L(s, "A1"))
    check("two more fit; none is started past 2^62 - 1", nums == [-3, -2, -1] and len(s.events("number-limit")) == 2, nums)
    check("nothing is emitted for a refused one", len(s.h.refs) == n0 + 2 * 19)
    s.send("A1", "B")
    s.flush()
    check("the old one goes on", lost(s) == 0)


def t_setup_outside_F_dropped():
    s = start("setup_outside_F", 504, delay=(1000, 2000))
    s.flush()
    D = s.h.devices["B1"]
    x = L(s, "B1")[0]
    before = len(s.got())
    s.h.process_dm(D, x, b"\x04\x00" + u64(9) + u64(1) + harness.content_text(1, [], b"x"))
    check("a Setup in a later message is dropped, content and all", len(s.got()) == before)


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
    low = min(L(s, "A1"), key=sessions.key).session_id
    retired = deleted = None
    for day in range(1, 35):
        s.wait(DAY)
        s.tick()
        x = by_id(s, "A1", low)
        if x is not None and x.status == "retired" and retired is None:
            retired = day
        if x is None and deleted is None:
            deleted = day
    # the very first tick only sets the time, so counting starts at the second
    check("the unused session is retired on the 8th counted day", retired == 9, retired)
    check("and deleted on the 31st", deleted == 32, deleted)
    check("at both ends", by_id(s, "B1", low) is None)
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_late_message_in_retired():
    """A simultaneous start; one message in the smaller session is 12 days on its way. The smaller
    one is retired at its receiver by then; the late message still opens."""
    s = Sim("late_in_retired", 402)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.setup("B1", "A1")
    small = min(L(s, "A1") + L(s, "B1"), key=sessions.key)
    frm = "A1" if small in L(s, "A1") else "B1"
    rec = "B1" if frm == "A1" else "A1"
    late = s.send(frm, "B" if frm == "A1" else "A", delay=12 * DAY)   # before the other setup arrives
    s.wait(MIN)
    for _ in range(4):
        s.wait(MIN)
        s.send("A1", "B")
        s.wait(MIN)
        s.send("B1", "A")
    s.wait(HOUR)
    for _ in range(11):
        s.wait(DAY)
        s.tick()
    r = [x for x in L(s, rec) if x.status == "retired"]
    s.wait(2 * DAY)
    s.tick()
    check("the smaller one is retired at the receiver before the late message", len(r) == 1)
    check("the late message opens", (rec, late) in s.got())
    check("nothing delivered was lost", lost(s) == 0)


def t_only_session_stays():
    s = start("only_session", 403)
    s.flush()
    for _ in range(45):
        s.wait(DAY)
        s.tick()
    check("the only session is neither retired nor deleted",
          [x.status for x in L(s, "A1")] == ["established"] and [x.status for x in L(s, "B1")] == ["established"])
    ok, rows = final(s)
    check("and still works after 45 days", ok, rows)


class _Dev:
    name = "X"
    session_day = None


def t_day_counting():
    d = _Dev()
    t0 = 1_764_000_000_000
    check("the very first tick only sets the time", sessions.count_day(d, t0) is False and d.session_day == t0)
    check("a tick within the day counts nothing", sessions.count_day(d, t0 + DAY - 1) is False)
    check("a tick a day later counts one", sessions.count_day(d, t0 + DAY) is True)
    check("a clock a year ahead counts one day", sessions.count_day(d, t0 + 366 * DAY) is True
          and sessions.count_day(d, t0 + 366 * DAY + HOUR) is False)
    check("a clock read earlier moves it back and counts nothing",
          sessions.count_day(d, t0 + 2 * DAY) is False and d.session_day == t0 + 2 * DAY)
    check("then a day after that counts", sessions.count_day(d, t0 + 3 * DAY) is True)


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
    first = min(L(s, "B1"), key=sessions.key).session_id
    check("B holds three; the smallest leaves (below one the peer was heard in)",
          len(L(s, "B1")) == 3 and by_id(s, "B1", first).leaving and sum(x.leaving for x in L(s, "B1")) == 1)
    check("at A, which heard B in none, all three stay", not any(x.leaving for x in L(s, "A1")))
    gone = None
    for day in range(1, 7):
        s.wait(DAY)
        s.tick()
        if by_id(s, "B1", first) is None and gone is None:
            gone = day
    check("the leaving one is deleted at the 4th tick that counts", gone == 4, gone)
    s.send("B1", "A")
    s.flush()
    check("once A hears B in the greatest, the smallest at A leaves",
          sum(x.leaving for x in L(s, "A1")) == 1 and min(L(s, "A1"), key=sessions.key).leaving)


def t_leaving_stays_retired():
    s = Sim("leaving_retired", 432)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.flush()
    late = s.send("A1", "B", delay=HOUR)      # in the first session, late
    s.setup("A1", "B1")
    s.wait(MIN)
    s.setup("A1", "B1")
    s.wait(3 * MIN)
    first = min(L(s, "B1"), key=sessions.key)
    check("the first session leaves at B", first.leaving)
    s.wait(HOUR)
    check("a late message still opens in it", ("B1", late) in s.got())
    check("and it stays leaving (retired)", first.leaving and first.status == "retired")


def t_held_max():
    s = Sim("held_max", 433)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    n = sessions.SESSIONS_HELD_MAX
    for _ in range(n + 2):
        s.setup("A1", "B1")
        s.wait(MIN)
        s.flush()
    a, b = L(s, "A1"), L(s, "B1")
    check(f"at most SESSIONS_HELD_MAX ({n}) are held at both ends", len(a) == n and len(b) == n, (len(a), len(b)))
    check("at B, leaving ones made room", sum(1 for e in s.events("delete-held-max") if e[0] == "B1") == 2)
    check("at A (heard in none), the smallest went: both hold the same sessions",
          sorted(x.number for x in a) == sorted(x.number for x in b))
    check("both send in the greatest", s.sending("A1", "B1") == s.sending("B1", "A1"))


def t_in_use_never_leaves():
    """B's own unanswered session is the greatest; A's late setup makes three at B."""
    s = start("in_use_stays", 434, delay=(1000, 2000))
    s.flush()
    s.links[("A1", "B1")].delay = (HOUR, HOUR)
    s.setup("A1", "B1")                       # A's second, an hour on its way
    s.wait(MIN)
    s.links[("A1", "B1")].delay = (1000, 2000)
    s.links[("B1", "A1")].up = False
    s.setup("B1", "A1")                       # B's, lost: unanswered at B, the greatest
    s.links[("B1", "A1")].up = True
    s.wait(2 * HOUR)
    u = s.h.active_session(s.h.devices["B1"], (ACC["A"], s.h.devices["A1"].device_id))
    check("B's own greatest is in use and isn't leaving", u is not None and u.mine and not u.leaving)
    check("one of the others leaves", sum(x.leaving for x in L(s, "B1")) == 1)


# --- rule 4 -------------------------------------------------------------------------------------

def t_copies_by_count():
    s = Sim("copies_count", 441)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    at = copies_at(s, "A1", "B", 300, gap=1_000)
    check("copies with the 32nd, 64th, 128th and 256th envelope", at == [32, 64, 128, 256], at)


def t_copies_by_time():
    """§3.7 rule 4 with §6.7 point 3 (3363617): the next copy once d + (x mod (d // 4 + 1)) ms have
    passed, d = min(10 min · 2^k, 1 day), x drawn when the session is made and after each copy."""
    s = Sim("copies_time", 442)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    x = L(s, "A1")[0]
    at, exp, xs = [], [], [x.copy_x]
    for i in range(1, 41):
        c0 = len(s.events("copy"))
        s.wait(7 * MIN)
        d = min(10 * MIN << x.step, DAY)
        due = s.t + 1 - x.copy_ms >= d + x.copy_x % (d // 4 + 1)   # Sim.send advances 1 ms
        s.send("A1", "B")
        if due:
            exp.append(i)
        if len(s.events("copy")) > c0:
            at.append(i)
            xs.append(x.copy_x)
    check("copies after 10, 20, 40, 80 ... min and a drawn quarter more", at == exp and len(at) == 4, (at, exp))
    check("  a new x after each copy", len(set(xs)) == len(xs), xs)
    s = Sim("copies_time_none", 442)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    s.wait(MIN)
    s.send("A1", "B")
    x = L(s, "A1")[0]
    wait = 10 * MIN + x.copy_x % (10 * MIN // 4 + 1)
    s.wait(wait - MIN - 3)
    c0 = len(s.events("copy"))
    s.send("A1", "B")
    check("no copy 1 ms before the drawn time", len(s.events("copy")) == c0)


def t_copies_step_to_a_day():
    s = Sim("copies_day", 443)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    at = copies_at(s, "A1", "B", 24 * 8, gap=HOUR)
    gaps = [b - a for a, b in zip(at, at[1:])]
    check("the step grows to a day, and a quarter more at most", all(24 <= g <= 31 for g in gaps[-3:]) and len(gaps) >= 8, gaps)


def t_copies_of_every_unanswered():
    """A's first session is unanswered (setup lost) and carried an envelope; A's second one is
    answered and in use. The first one's setup goes again with envelopes in the second."""
    s = Sim("copies_every", 444)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    s.send("A1", "B")
    first = L(s, "A1")[0]
    s.links[("A1", "B1")].up = True
    s.wait(MIN)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.send("B1", "A")
    s.flush()
    copies_at(s, "A1", "B", 3, gap=11 * MIN)
    s.flush()
    check("the first one's setup goes with envelopes in the second",
          any(e[2] == first.session_id.hex() for e in s.events("copy")))
    check("and B opens what A sent in the first", lost(s) == 0)


def t_no_copies_after_rule2_retired():
    """A's setup never gets through (its fragments are lost); B's, a second later, has the greater
    number and is used. A's own one is unanswered: its copies go until rule 2 retires it."""
    s = Sim("copies_retired", 445)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.links[("A1", "B1")].frag_up = False
    s.tick()
    s.setup("A1", "B1")
    s.send("A1", "B")
    s.wait(1_000)
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    s.send("A1", "B")
    s.send("B1", "A")
    s.flush()
    mine = [x for x in L(s, "A1") if x.mine][0]
    for _ in range(9):
        s.wait(DAY)
        s.tick()
        s.send("A1", "B")
        s.send("B1", "A")
    c0 = len(s.events("copy"))
    for _ in range(3):
        s.wait(DAY)
        s.send("A1", "B")
    check("A's unanswered one had copies", any(e[2] == mine.session_id.hex() for e in s.events("copy")))
    check("rule 2 retired it", mine.rule2_retired)
    check("then its setup goes no more", len(s.events("copy")) == c0)
    s.flush()
    check("only the one envelope sent in A's own session is lost (its setup never arrives)", lost(s) == 1, lost(s))


# --- rule 5 -------------------------------------------------------------------------------------

def t_only_reads():
    s = start("only_reads", 435, delay=(1000, 30000))
    s.flush()
    at = renewals_at(s, "A1", "B", 4100, gap=10_000)
    s.flush()
    check("B only reads: a new session once PN + Ns reaches 2 000, then every 2 000", len(at) == 2
          and at[1] - at[0] == 1999, at)
    check("nothing delivered was lost", lost(s) == 0)
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_writes_gets_nothing():
    s = start("writes_nothing", 436, delay=(1000, 2000))
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(2100):
        s.wait(10_000)
        s.send("B1", "A")
    s.flush()
    check("B, who writes but gets nothing, renews once its chain reaches 2 000",
          len([e for e in s.events("renew") if e[0] == "B1"]) == 1)
    check("A opened everything", lost(s) == 0)
    ok, rows = final(s)
    check("the chat goes on", ok, rows)


def t_exact_limit():
    """B reads F of A's chain c-1 only, then answers; c-1 is 1 000 long. A's chain c runs to the
    last envelope rule 5 allows: 1 998 are missing at B when it comes, and it opens."""
    s = Sim("exact_limit", 437)
    for k in s.links:
        s.links[k].delay = (1, 1)
    s.setup("A1", "B1")
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(999):
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    s.send("B1", "A")
    s.flush()
    s.links[("A1", "B1")].up = False
    x = L(s, "A1")[0]
    while x.st.ec["PN"] + x.st.ec["Ns"] < sessions.MAX_SKIPPED_KEYS - 1:
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    mark = len(s.msgs)
    s.send("A1", "B")
    s.flush()
    check("the last envelope before a renewal (1 998 missing) opens",
          lost(s, since=mark) == 0 and s.events("renew") == [] and (x.st.ec["PN"], x.st.ec["Ns"]) == (1000, 1000),
          (x.st.ec["PN"], x.st.ec["Ns"]))
    s.send("A1", "B")
    s.flush()
    check("the next goes in a new session, and opens", len(s.events("renew")) == 1 and lost(s, since=mark) == 0)


# --- rule 6 -------------------------------------------------------------------------------------

def t_newer_prekey():
    s = Sim("newer_prekey", 438)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    s.send("A1", "B")
    s.prekey("B1", 8, 0x38)
    s.prekey_delete("B1", 7)
    s.links[("A1", "B1")].up = True
    s.send("A1", "B")
    s.flush()
    check("a newer prekey while unanswered: the next envelope goes in a new session",
          [e[3] for e in s.events("renew")] == ["rule6"])
    s.send("B1", "A")
    s.flush()
    ok, rows = final(s)
    check("the chat goes on in it", ok, rows)


# --- rule 7 -------------------------------------------------------------------------------------

def t_held_max_after_rule7():
    """§3.4 step 8 (3839767): rules 1, 7 and 3, in this order. A holds B's session Y (heard, the
    smallest) and five of its own that B never got (none is below a heard one, so none leaves).
    B forgets and sets up Z: rule 7 makes Y leave first, so Y is the one that makes room."""
    s = Sim("held_max_after_rule7", 447)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    y = L(s, "A1")[0]
    s.links[("A1", "B1")].up = False
    for _ in range(sessions.SESSIONS_HELD_MAX - 1):
        s.setup("A1", "B1")
        s.wait(MIN)
    check("A holds SESSIONS_HELD_MAX, none leaving",
          len(L(s, "A1")) == sessions.SESSIONS_HELD_MAX and not any(x.leaving for x in L(s, "A1")))
    s.forget("B1")
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    gone = [e[2] for e in s.events("delete-held-max") if e[0] == "A1"]
    check("the forgotten Y made room, not the smallest of A's own", gone == [y.session_id.hex()], gone)
    check("A's five and the new one stay", len(L(s, "A1")) == sessions.SESSIONS_HELD_MAX)


# --- §6.4 shares and §6.6 chunks (f224c451), on scripts with the lines of m1-scripts/s6 ----------

S6_HEAD = """hushpeer-m1-script 1
name {name}
seed 66
now 1764000000000
device A1 account {a} device_id {da} dik_seed {ka} spk_id 1 spk_seed {sa}
device B1 account {b} device_id {db} dik_seed {kb} spk_id 7 spk_seed {sb}
""".format(name="{name}", a="a1" * 32, da="11" * 16, ka="21" * 32, sa="31" * 32,
           b="b2" * 32, db="13" * 16, kb="23" * 32, sb="33" * 32)
CC = "c3" * 32


def s6_run(name, lines):
    h = harness.Harness(text=S6_HEAD.replace("{name}", name) + "\n".join(lines) + "\n")
    h.run()
    return h


def oid(n):
    return (0x1000 + n).to_bytes(8, "big").hex()


def real_oid(n, count, typ=0x13):
    """The object_id of the made-up object with label oid(n) (§13.2 `pieces`)."""
    return harness.made_up_fragments(typ, bytes.fromhex(oid(n)), count)[0][1:9]


def objs(h, D):
    return {k[1]: (k, f) for k, f in D.fragments.items()}


def owner(h, D, n, count):
    k, f = objs(h, D)[real_oid(n, count)]
    return h.owner_of(k, f)


def t_fragment_shares():
    t0 = 1764000000001
    L = [f"{t0 + i} pieces B1 object {oid(i)} count 3 pieces 1 via link 1" for i in range(17)]
    h = s6_run("shares_link", L)
    D = h.devices["B1"]
    check("a link holds at most 16: the 17th takes the place of one of its own",
          len(D.fragments) == 16 and real_oid(16, 3) in objs(h, D))
    # a contact's 16 over a bound link, then 48 of strangers and links: all 64; then more
    L = [f"{t0 + i} pieces B1 object {oid(i)} count 3 pieces 1 via account {CC}" for i in range(16)]
    L += [f"{t0 + 16 + i} pieces B1 object {oid(16 + i)} count 3 pieces 1" + (f" via link {i % 3}" if i % 4 else "")
          for i in range(48)]
    L += [f"{t0 + 64 + i} pieces B1 object {oid(64 + i)} count 3 pieces 1" for i in range(10)]
    h = s6_run("shares_all", L)
    D = h.devices["B1"]
    mine = [k for k, f in D.fragments.items() if h.owner_of(k, f) == ("account", bytes.fromhex(CC))]
    check("all 64 taken: a stranger's new one takes another's place, never the contact's",
          len(D.fragments) == 64 and len(mine) == 16)
    # accounts own at most 48. Four accounts bring 16 each: the fourth's take the places of the
    # accounts that own the most, and a stranger's then still finds one of the 16 left to links
    L = [f"{t0 + i} pieces B1 object {oid(i)} count 3 pieces 1 via account {bytes([0xc0 + i // 16]).hex() * 32}"
         for i in range(64)]
    L += [f"{t0 + 64} pieces B1 object {oid(99)} count 3 pieces 1"]
    h = s6_run("shares_bound", L)
    D = h.devices["B1"]
    per = {}
    for k, f in D.fragments.items():
        per[h.owner_of(k, f)] = per.get(h.owner_of(k, f), 0) + 1
    check("accounts own 48 at most, the fourth as many as the others", len(D.fragments) == 49
          and sorted(per.get(("account", bytes([0xc0 + k]) * 32), 0) for k in range(4)) == [12, 12, 12, 12], per)
    check("  and a stranger's finds a place", h.out[-1].endswith("held"), h.out[-1])
    # whose it is: whoever's brought most of its kept fragments; a tie stays (pieces k includes
    # fragment 0, which checks the object; one that is here already is dup and counts for nobody)
    L = [f"{t0} pieces B1 object {oid(1)} count 6 pieces 1 via link 1",
         f"{t0 + 1} pieces B1 object {oid(1)} count 6 pieces 2 via link 2",
         f"{t0 + 2} pieces B1 object {oid(2)} count 6 pieces 1 via account {CC}",
         f"{t0 + 3} pieces B1 object {oid(2)} count 6 pieces 3 via link 2",
         f"{t0 + 4} pieces B1 object {oid(3)} count 6 pieces 2",
         f"{t0 + 5} pieces B1 object {oid(3)} count 6 pieces 3 via link 3",
         f"{t0 + 6} pieces B1 object {oid(3)} count 6 pieces 4 via link 4"]
    h = s6_run("owner", L)
    D = h.devices["B1"]
    check("a tie stays whose it was", owner(h, D, 1, 6) == ("link", 1), owner(h, D, 1, 6))
    check("two new ones against one take an account's object over, for a link too", owner(h, D, 2, 6) == ("link", 2))
    check("what nobody is known to have brought: the first who brings one more has it, a tie then stays",
          owner(h, D, 3, 6) == ("link", 3), owner(h, D, 3, 6))
    by = objs(h, D)[real_oid(3, 6)][1]["by"]
    check("  and duplicates count for nobody", by == {("link", 3): 1, ("link", 4): 1}, by)
    # an object ends 144 h after its first fragment, whatever came since
    H = 3600 * 1000
    L = [f"{t0 + k * 48 * H} pieces B1 object {oid(5)} count 6 pieces {k + 1} via link 1" for k in range(4)]
    L += [f"{t0 + 144 * H} tick B1", f"{t0 + 144 * H} pending B1",
          f"{t0 + 144 * H + 1} tick B1", f"{t0 + 144 * H + 1} pending B1"]
    h = s6_run("life", L)
    pend = [l for l in h.out if " PENDING " in l]
    check("144 h after the first it stays, and 1 ms later it ends", pend[0].split()[3] == "1" and pend[1].split()[3] == "0", pend)


def recv(h):
    return [l.split()[-1] for l in h.out if " RECV " in l]


def t_unchecked():
    """§6.4 (3363617): fragments before fragment 0, held by bringer, and the merge (Q-CB-3, 5, 7)."""
    t0 = 1764000000001
    # three links bring parts of one object; then the real fragment 0 from a fourth
    L = [f"{t0} pieces B1 object {oid(1)} count 6 pieces 1-3 via link 1",
         f"{t0 + 1} pieces B1 object {oid(1)} count 6 pieces 2-4 wrong 01 via link 2",
         f"{t0 + 2} pieces B1 object {oid(1)} count 6 pieces 4-4 via link 3",
         f"{t0 + 3} pending B1"]
    h = s6_run("unchecked", L)
    D = h.devices["B1"]
    pend = [l for l in h.out if " PENDING " in l][-1].split()
    check("three unchecked objects with one id, in the draw's order (Q-CB-5)", pend[3:] ==
          ["3", f"{real_oid(1, 6).hex()}:3", f"{real_oid(1, 6).hex()}:3", f"{real_oid(1, 6).hex()}:1"], pend)
    k = [k for k in D.fragments if k[2] == ("link", 1)][0]
    check("  the weight's n is over all of them together", h.weight_n(D, k) == 4, h.weight_n(D, k))
    h.feed(99, f"{t0 + 4} pieces B1 object {oid(1)} count 6 pieces 0-0 via link 4")
    o = list(D.fragments.items())
    check("fragment 0 merges them into one checked object", len(o) == 1 and o[0][0][2] == harness.CHECKED, o)
    f = o[0][1]
    check("  of what fits the list the first for each index stays", sorted(f["data"]) == [0, 1, 2, 3, 4])
    check("  whose: most staying fragments (Q-CB-7)", f["owner"] == ("link", 1) and
          f["by"] == {("link", 1): 3, ("link", 3): 1, ("link", 4): 1}, (f["owner"], f["by"]))
    check("  the wrong ones left seen_envelope", len(D.seen_envelope) == 5, len(D.seen_envelope))
    # a tie goes to the one whose first staying fragment came first
    L = [f"{t0} pieces B1 object {oid(2)} count 3 pieces 2-2 via link 2",
         f"{t0 + 1} pieces B1 object {oid(2)} count 3 pieces 0-0 via link 1"]
    D = s6_run("tie", L).devices["B1"]
    check("a tie: the one that came first", list(D.fragments.values())[0]["owner"] == ("link", 2))
    # only nobody: nobody's
    L = [f"{t0} pieces B1 object {oid(2)} count 3 pieces 1-1",
         f"{t0 + 1} pieces B1 object {oid(2)} count 3 pieces 0-0"]
    D = s6_run("nobody", L).devices["B1"]
    check("what only nobody brought is nobody's", list(D.fragments.values())[0]["owner"] is None)
    # complete at once: no place, nothing drawn (Q-CB-3)
    L = [f"{t0 + i} pieces B1 object {oid(i)} count 3 pieces 1 via link 1" for i in range(16)]
    L += [f"{t0 + 20} pieces B1 object {oid(30)} count 2 pieces 1-1 via link 2",
          f"{t0 + 21} pieces B1 object {oid(30)} count 2 pieces 0-0 via link 1",
          f"{t0 + 22} pieces B1 object {oid(31)} count 1 pieces 1 via link 1"]
    h = s6_run("at_once", L)
    D = h.devices["B1"]
    check("with a full share, objects complete at once draw nothing (Q-CB-3)",
          len(D.fragments) == 16 and not [e for e in h.events if e[1] == "fragment-object-drawn"], h.events)
    check("  the second gave its unchecked object's place up; both completed Malformed (zeros aren't a setup)",
          recv(h)[-3:] == ["held", "Malformed", "Malformed"], recv(h)[-3:])
    # limits of one unchecked object: 4 for an index, 64 in all (here count 33 has 32 others)
    L = [f"{t0 + k} pieces B1 object {oid(4)} count 3 pieces 1-1 wrong {k + 1:02x} via link 1" for k in range(5)]
    h = s6_run("per_index", L)
    check("4 different fragments for one index, the 5th finds no room", recv(h) == ["held"] * 4 + ["HoldFull"], recv(h))
    L = [f"{t0 + k} pieces B1 object {oid(4)} count 33 pieces 1-32 wrong {k + 1:02x} via link 1" for k in range(3)]
    h = s6_run("per_object", L)
    check("64 in one unchecked object", recv(h).count("held") == 64 and recv(h)[64:] == ["HoldFull"] * 32,
          (recv(h).count("held"), recv(h)[64:66]))


def t_draw_mapping():
    """§6.4: 8 bytes big-endian mod W, candidates ascending by object_id, w = 720720 / min(n, 16)."""
    h = s6_run("draw", [])
    D = h.devices["B1"]
    for n, k in ((5, 1), (3, 16), (9, 20), (1, 2)):
        D.fragments[(0x13, bytes.fromhex(oid(n)), harness.CHECKED)] = {
            "data": dict.fromkeys(range(k)), "hashes": [], "owner": None}
    probe = harness.prims.Drbg(66, "B1")
    x = int.from_bytes(probe.draw(8), "big")
    ws = [(oid(1), 360360), (oid(3), 45045), (oid(5), 720720), (oid(9), 45045)]
    x %= sum(w for _, w in ws)
    for o, w in ws:
        if x < w:
            want = o
            break
        x -= w
    h.drop_drawn(D, list(D.fragments))
    check("the drawn one is the one the mapping names",
          (0x13, bytes.fromhex(want), harness.CHECKED) not in D.fragments and len(D.fragments) == 3)


def t_object_id_mismatch():
    """§6.4 steps 4 and 5: a fragment 0 that doesn't fit its object_id, or another fragment that
    doesn't fit the list, is undecryptable and neither kept nor seen."""
    L = [f"1764000000001 pieces B1 object {oid(7)} count 2 pieces 1 wrong 01 via link 1",
         f"1764000000002 pieces B1 object {oid(7)} count 2 pieces 1 wrong 01 via link 1",
         f"1764000000003 pieces B1 object {oid(7)} count 2 pieces 1 via link 1",
         f"1764000000004 pieces B1 object {oid(7)} count 2 pieces 1-1 wrong 01 via link 1",
         f"1764000000005 pieces B1 object {oid(7)} count 2 pieces 1-1 wrong 01 via link 1"]
    h = s6_run("oid_mismatch", L)
    check("made-up ones are undecryptable each time, the real fragment 0 is held",
          recv(h) == ["undecryptable", "undecryptable", "held", "undecryptable", "undecryptable"], recv(h))


def t_half_of_the_hold():
    """§6.5, §6.6 (78b36820): at most 500 of the 1000 held envelopes and chunks from one bringer,
    an own device excepted."""
    h = s6_run("half", [])
    D = h.devices["B1"]
    env = lambda k, typ: (bytes([typ]) + k.to_bytes(16, "big") + b"\0\0\0\x01" + bytes(379) if typ == harness.T_CHUNK
                          else bytes([typ]) + k.to_bytes(4, "big") + bytes(395))
    out = []
    for typ, name in ((harness.T_RATCHET, "envelopes"), (harness.T_CHUNK, "chunks")):
        h.out.clear()
        for k in range(501):
            h.do_deliver(f"{name}:{k}", D, env=env(k, typ), bringer=("link", 1))
        r = recv(h)
        check(f"{name}: 500 from one link, the 501st finds no room", r.count("held") == 500 and r[-1] == "HoldFull", r[-2:])
        h.out.clear()
        for k in range(501, 1002):
            h.do_deliver(f"{name}:{k}", D, env=env(k, typ), bringer=("account", D.account))
        r = recv(h)
        check(f"{name}: an own device is excepted, and the 1000 are the bound", r.count("held") == 500 and r[-1] == "HoldFull", r[-2:])


def t_tags():
    """§6.7 table and Q-CB-2: what comes under which tag at which device."""
    t0 = 1764000000001
    L = [f"{t0} pieces B1 object {oid(1)} count 1 pieces 1 type 16 under account",
         f"{t0 + 1} pieces B1 object {oid(2)} count 1 pieces 1 type 13 under account",
         f"{t0 + 2} pieces B1 object {oid(3)} count 1 pieces 1 type 14",
         f"{t0 + 3} pieces B1 object {oid(4)} count 1 pieces 1 type 15",
         f"{t0 + 4} pieces B1 object {oid(5)} count 1 pieces 1 type 16 under reply",
         f"{t0 + 5} pieces B1 object {oid(6)} count 2 pieces 1 type 13 under lan"]
    h = s6_run("tags", L)
    check("by the table and the rows (Q-CB-2, Q-CB-4)", recv(h) ==
          ["ok", "Malformed", "Malformed", "ok", "Malformed", "Malformed"], recv(h))


def t_chunks_count_once_they_open():
    s = Sim("chunks_open", 449)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.flush()
    s.links[("A1", "B1")].up = False
    n0 = len(s.h.refs)
    s._line(f"{s.t} send A1 {ACC['B'].hex()} text {(b'x' * 2000).hex()}")
    chunks, ptr = list(range(n0, n0 + 6)), n0 + 6
    for k in range(5):
        s._line(f"{s.t} deliver_changed {chunks[0]} B1 byte 100 xor {k + 1:02x}")
    res = [l.split()[-1] for l in s.h.out[-5:]]
    check("before the pointer, 4 made-up chunks for one index are held, the 5th finds no room",
          res == ["held"] * 4 + ["HoldFull"], res)
    s._line(f"{s.t} deliver {ptr} B1")
    check("with the pointer the made-up ones go, and leave seen_envelope",
          not s.h.devices["B1"].chunks and len(s.h.devices["B1"].pending_ptr) == 1)
    s._line(f"{s.t} deliver_changed {chunks[0]} B1 byte 100 xor 01")
    check("with the pointer here a made-up chunk is undecryptable", s.h.out[-1].endswith("undecryptable"))
    for c in chunks:
        s._line(f"{s.t} deliver {c} B1")
    check("the real ones complete it", any(" MSG " in l and " B1 " in l for l in s.h.out[-3:]))


def t_author_limit():
    """§6.6: an author's pending contents take at most PENDING_CONTENT_MAX; the one that got nothing
    new for the longest time goes first, never the one that just did."""
    s = Sim("author_limit", 450)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.flush()
    s.links[("A1", "B1")].up = False
    D = s.h.devices["B1"]
    keep = harness.PENDING_CONTENT_MAX
    harness.PENDING_CONTENT_MAX = harness.ENVELOPE_LEN * 10          # ten pointers' worth, for a short test
    try:
        ptrs = []
        for i in range(11):
            s.wait(10)
            s._line(f"{s.t} send A1 {ACC['B'].hex()} text {(bytes([0x41 + i]) * 2000).hex()}")
            ptrs.append(len(s.h.refs) - 1)
        for r in ptrs:
            s.wait(10)
            s._line(f"{s.t} deliver {r} B1")
        check("the author's contents fit the limit", harness.ENVELOPE_LEN * len(D.pending_ptr) <= harness.PENDING_CONTENT_MAX,
              len(D.pending_ptr))
    finally:
        harness.PENDING_CONTENT_MAX = keep
    gone = [e for e in s.h.events if e[1] == "content-dropped"]
    check("the oldest went, one", len(gone) == 1)


def t_forgotten():
    s = start("forgotten", 439, delay=(1000, 2000))
    s.flush()
    s.forget("B1")
    s.setup("B1", "A1")
    s.wait(MIN)
    s.flush()
    old = min(L(s, "A1"), key=sessions.key)
    check("A finds its old session forgotten: it leaves", old.forgotten and old.leaving)
    s.send("A1", "B")
    s.flush()
    check("A renews with its next envelope", [e[3] for e in s.events("renew") if e[0] == "A1"] == ["rule7"])
    ok, rows = final(s)
    check("both use the renewal", ok, rows)


def t_late_first_setup():
    """A starts X (setup 2 h late) and writes in it; B starts Y; A answers in Y; X's setup then
    reaches B with known = 0: Y looks forgotten. B renews; nothing is lost."""
    for ticks in (False, True):
        s = Sim("late_first", 630)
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
        s.advance(s.t + 31 * MIN)
        for _ in range(5):
            s.wait(MIN)
            s.send("A1", "B")
            s.wait(MIN)
            s.send("B1", "A")
        s.advance(s.t + 2 * HOUR)
        for day in range(10):
            for _ in range(20):
                s.wait(71 * MIN)
                s.send("A1", "B")
                s.wait(MIN)
                s.send("B1", "A")
            if ticks:
                s.tick()
        s.flush()
        check(f"late first setup ({'ticks' if ticks else 'no ticks'}): nothing lost", lost(s) == 0, lost(s))
        check("  and both ends agree", s.sending("A1", "B1") == s.sending("B1", "A1"))


# --- §6.4: a dropped object's fragments leave seen_envelope -----------------------------------

def t_dropped_fragments_unseen():
    s = Sim("fragments_unseen", 446)
    s.tick()
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    for r in range(10):
        s._line(f"{s.t} deliver {r} B1")
    s.wait(4 * DAY)
    s.tick()
    for r in range(19):
        s._line(f"{s.t} deliver {r} B1")
    check("after the incomplete object is dropped, the same fragments complete it", len(L(s, "B1")) == 1)


# --- the network: loss, delay, both renewing, rest --------------------------------------------

def t_loss_chat():
    for seed in (417, 418):
        s = start("loss_chat", seed, loss=0.3)
        for i in range(1200):
            s.wait(MIN)
            s.send("A1" if i % 2 else "B1", "B" if i % 2 else "A")
        s.flush()
        check(f"30% loss, 1 200 messages (seed {seed}): nothing delivered lost", lost(s) == 0, lost(s))
        ok, rows = final(s)
        check("  and the chat goes on", ok, rows)


def t_delay_chat():
    s = start("delay_chat", 446, delay=(MIN, 6 * HOUR))
    for i in range(3000):
        s.wait(20_000)
        s.send("A1" if i % 3 else "B1", "B" if i % 3 else "A")
    s.flush()
    check("delays 1 min .. 6 h, 3 000 messages: nothing lost", lost(s) == 0, lost(s))
    ok, rows = final(s)
    check("  and the chat goes on", ok, rows)


def t_both_renew_at_once():
    for d in (1000, 30 * MIN, 2 * HOUR):
        s = start(f"both_renew_{d}", 447, delay=(1000, 2000))
        s.flush()
        for k in s.links:
            s.links[k].delay = (d, d)
        for _ in range(4100):
            s.wait(5_000)
            s.send("A1", "B")
            s.send("B1", "A")
        s.flush()
        check(f"both renew at once, fixed delay {d // 1000} s: nothing lost", lost(s) == 0, lost(s))
        ok, rows = final(s)
        check("  and they agree", ok, rows)


def t_rest_weeks():
    s = start("rest_weeks", 448)
    s.flush()
    for _ in range(6):
        s.days(7, step=DAY)
        s.send("A1", "B")
        s.flush()
    check("six weeks with a message a week: nothing lost", lost(s) == 0)
    ok, rows = final(s)
    check("  and the chat goes on", ok, rows)


TESTS = [t for n, t in sorted(globals().items()) if n.startswith("t_")]


def main():
    want = set(sys.argv[1:])
    for t in TESTS:
        if want and t.__name__ not in want:
            continue
        t0 = time.time()
        print(t.__name__, flush=True)
        t()
        print(f"  ({time.time() - t0:.1f} s)", flush=True)
    print(f"{FAILURES} failures")
    return FAILURES


if __name__ == "__main__":
    sys.exit(1 if main() else 0)
