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
    s = Sim("copies_time", 442)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    t0 = s.t
    at = copies_at(s, "A1", "B", 40, gap=7 * MIN)
    # the sends are 7 min + 1 ms apart (Sim.send advances 1 ms)
    exp, last, k = [], t0, 0
    for i in range(1, 41):
        t = t0 + i * (7 * MIN + 1)
        if t - last >= min(10 * MIN << k, DAY):
            exp.append(i)
            last, k = t, k + 1
    check("copies 10, 20, 40, 80 ... min after the one before", at == exp, (at, exp))


def t_copies_step_to_a_day():
    s = Sim("copies_day", 443)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    at = copies_at(s, "A1", "B", 24 * 6, gap=HOUR)
    gaps = [b - a for a, b in zip(at, at[1:])]
    check("the step grows to a day, and stays there", gaps[-3:] == [24, 24, 24], gaps)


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


def t_chunk_room_by_count():
    """§6.6 (3839767): with HELD_ENVELOPES_MAX chunks held, a chunk whose pointer is here finds
    room only if its index is below the pointer's count."""
    s = Sim("chunk_room", 448)
    h, D = s.h, s.h.devices["B1"]
    h.line = 1
    for i in range(harness.HELD_ENVELOPES_MAX):
        D.chunks[i.to_bytes(16, "big")] = {0: (b"", s.t)}
    cid = b"\xcc" * 16
    D.pending_ptr[cid] = {"CK": bytes(32), "content_hash": bytes(32), "content_len": 740, "count": 2,
                          "sender": None, "conv": None, "arrived_ms": s.t}

    def chunk(idx, count):
        env = b"\x01\x02" + cid + idx.to_bytes(2, "big") + count.to_bytes(2, "big") + bytes(386)
        h.refs.append(env)
        h.do_deliver(len(h.refs) - 1, D)
        return h.out[-1].split()[-1]

    check("index below the pointer's count: held", chunk(1, 4) == "held")
    check("index at or past the pointer's count: HoldFull", chunk(2, 4) == "HoldFull")
    check("  and not marked as seen", chunk(2, 4) == "HoldFull")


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
