"""M1b §3.7: which session is used, and when one takes the place of another (rules 1-7).

Written from the spec text only: `claude/m1b-long-silence` 66c37f1 (M1b §3.7, §6.4, §7.1, §7.3,
§13.4; M5a §7.7) and its review on `claude/review-long-silence` ce16955 (rule 7's 72 h, and
HoldFull in §6.4). The earlier versions of this file (the rules of 1235dba, and orch's proposals
v2 and v3) are gone; their findings are in reference/QUESTIONS.md (Q-SES-*, -V2-*, -V3-*).

Where the text leaves two readings, the one built here is a knob, named after its question in
QUESTIONS.md (Q-SES-F-*), so that the other can be measured.

The functions work on the harness's `Session` objects (harness.py) and draw no randomness. A
session has, besides its ratchet state `st`:

- `mine`: this device started it (role initiator); `number`, `known`: from its `F` (rule 1);
- `status`: "initiated" (mine, nothing of the peer opened yet), "established", "retired";
- `last_dec_seq`: the device's event counter at the last message that opened in it; for a session
  the peer started, `F` counts (§3.7: "a session the peer started is so at once, by F");
- `quiet_days` (rule 2; None while not counting), `rule2_retired`: rule 2 retired it;
- `leaving`, `leave_days` (rule 3, the state's `leaving days u32`), `forgotten` (rule 7);
- `carried`, `step`, `copy_ms` (rule 4: envelopes carried after F, the step k, the time the
  setup last went).
"""

DAY = 24 * 3600 * 1000
SESSION_RETIRE_AFTER_DAYS = 7          # SESSION_RETIRE_AFTER, 7 d
SKIPPED_KEY_LIFETIME_DAYS = 30         # SKIPPED_KEY_LIFETIME, 30 d
BUNDLE_MAX_LIFETIME_DAYS = 3           # BUNDLE_MAX_LIFETIME, 72 h
MAX_SKIPPED_KEYS = 2000
SESSIONS_PER_PEER_DEVICE = 2
SESSIONS_HELD_MAX = 5
SETUP_RESEND = 10 * 60 * 1000
SETUP_RESEND_ENVELOPES = 32
SESSION_NUMBER_LIMIT = 1 << 62

RETIRE_AT = SESSION_RETIRE_AFTER_DAYS + 1      # "retired on the 8th"
DELETE_AT = SKIPPED_KEY_LIFETIME_DAYS + 1      # "and deleted on the 31st"
LEAVE_DELETE_AT = BUNDLE_MAX_LIFETIME_DAYS + 1  # "at the 4th tick that counts"

KNOBS = {
    # Q-SES-F-1 (orch's ruling): at F, rule 7 before rule 3, so that a forgotten session makes no
    # other one leave. False: the order "1, 3 and 7" as first written.
    "rule7_before_rule3": True,
    # Q-SES-F-2 (orch's ruling): rule 3 "below a session the peer was heard in" counts a leaving or
    # retired one the peer was heard in too.
    "heard_includes_retired": True,
    # Q-SES-F-3 (orch's ruling): rule 4 "has carried an envelope after F" counts the envelope about
    # to go.
    "carried_includes_this": True,
    # Q-SES-F-4 (orch's ruling): rule 4 "has passed" is >=.
    "time_at_least": True,
    # L1 and L2 (orch's rulings after 3065c7b; not yet text): a copy also goes by itself, at the
    # first tick at or after its time (Q-SES-F-14), if the session carried an envelope in the last
    # 72 h; and an incomplete object's 72 h count from its last new fragment.
    "copy_by_itself": True,
    "object_age_from_last_new": True,
    # L6 (orch's proposal after 4th commit; measured): which session SESSIONS_HELD_MAX takes.
    # "text": the smallest leaving one, else the smallest but not the greatest heard in.
    # "a": a forgotten one whose 72 h haven't begun doesn't count as leaving; 1. the smallest
    #      leaving one whose 72 h run; 2. else the smallest of the others, never the greatest heard
    #      in nor the one in use before the new one.
    # "b": as "a", but in 2. forgotten ones whose 72 h haven't begun go last.
    "held_max": "text",
}


def key(s):
    """Rule 1: sessions are ordered by (number, session_id), the id as a byte string."""
    return (s.number, s.session_id)


def heard(s):
    return s.last_dec_seq is not None


def unanswered(s):
    return s.mine and not heard(s)


def in_use(L):
    """Rule 1: the greatest (number, id) of those that aren't retired (leaving ones are retired)."""
    c = [s for s in L if s.status != "retired"]
    return max(c, key=key) if c else None


def next_number(highest, now_s):
    """Rule 1: max(highest + 1, now in seconds); None if it would be 2^62 or more."""
    n = max(highest + 1, now_s)
    return None if n >= SESSION_NUMBER_LIMIT else n


def due(s):
    """Rule 5: the next envelope goes in a new session once PN + Ns >= MAX_SKIPPED_KEYS."""
    ec = s.st.ec
    return ec["PN"] + ec["Ns"] >= MAX_SKIPPED_KEYS


# --- rule 3: leaving ------------------------------------------------------------------------

def start_leaving(x, events, who, why="leave"):
    if not x.leaving:
        x.leaving = True
        x.leave_days = 0
        x.status = "retired"
        events.append((who, why, x.session_id.hex()))


def rule3(L, events, who):
    """Whenever a session is added or a message opens: if more than SESSIONS_PER_PEER_DEVICE aren't
    leaving, the smallest of those below a session the peer was heard in starts to leave; never
    the session in use, and a forgotten session makes no other one leave. One at a time."""
    live = [x for x in L if not x.leaving]
    if len(live) <= SESSIONS_PER_PEER_DEVICE:
        return
    hk = [key(y) for y in L if heard(y) and not y.forgotten
          and (KNOBS["heard_includes_retired"] or y.status != "retired")]
    u = in_use(L)
    cands = [x for x in live if x is not u and any(k > key(x) for k in hk)]
    if cands:
        start_leaving(min(cands, key=key), events, who)


def held_max_victim(L):
    """Rule 3: SESSIONS_HELD_MAX are held and a new one comes: the smallest leaving one goes at
    once, else the smallest, but not the greatest one the peer was heard in (Q-SES-F-5: of those
    held, the new one not counted). KNOBS["held_max"] "a" and "b": orch's proposals for L6."""
    mode = KNOBS["held_max"]
    h = [x for x in L if heard(x)]
    g = max(h, key=key) if h else None
    if mode == "text":
        leaving = [x for x in L if x.leaving]
        if leaving:
            return min(leaving, key=key)
        return min((x for x in L if x is not g), key=key)
    running = [x for x in L if x.leaving and leave_counts(x, L)]
    if running:
        return min(running, key=key)
    u = in_use(L)          # the one in use before the new one takes over
    rest = [x for x in L if x is not g and x is not u]
    if mode == "b":
        return min(rest, key=lambda x: (x.forgotten and x.leaving and not leave_counts(x, L), key(x)))
    return min(rest, key=key)


def rule7(L, new, known, events, who):
    """A setup arrives whose `known` is below the number of a session held here that the peer
    started or was heard in: each such session starts to leave at once and is never sent in again.
    Returns True if one was found (this device then renews)."""
    found = False
    for x in L:
        if x is new or not heard(x) or x.number <= known:
            continue
        found = True
        if not x.forgotten:
            x.forgotten = True
            events.append((who, "forgotten", x.session_id.hex()))
        start_leaving(x, events, who, "leave-forgotten")
    return found


# --- rule 2 ---------------------------------------------------------------------------------

def opened(s, L, events, who):
    """A message opened in s: its count ends, the others' start; established again unless leaving
    (rule 2); then rule 3."""
    s.quiet_days = None
    if s.status == "initiated":
        s.status = "established"
    elif s.status == "retired" and not s.leaving:
        s.status = "established"
        s.rule2_retired = False
        events.append((who, "established-again", s.session_id.hex()))
    for x in L:
        if x is not s and x.quiet_days is None:
            x.quiet_days = 0
    rule3(L, events, who)


def leave_counts(s, L):
    """Rule 3's 72 h; for a forgotten session (rule 7, review ce16955) only once the peer was heard
    in a greater session that it hasn't forgotten. Q-SES-F-7: read at each tick that counts, as
    the state holds no mark that they began."""
    if not s.forgotten:
        return True
    return any(heard(y) and not y.forgotten and key(y) > key(s) for y in L)


def count_day(dev, now):
    """Rule 2: at most one day a day, as M5a §4.5 (B7). The very first tick only sets the time."""
    last = dev.session_day
    if last is None:
        dev.session_day = now
        return False
    if now < last:
        dev.session_day = now
        return False
    if now - last >= DAY:
        dev.session_day = now
        return True
    return False


def tick(dev, groups, now, events):
    """Rule 2, and rule 3's deletion. groups: peer -> list of sessions. Returns those to delete."""
    counted = count_day(dev, now)
    gone = []
    for peer, L in groups.items():
        if counted:
            for s in L:
                if s.quiet_days is not None:
                    s.quiet_days += 1
                if s.leaving and leave_counts(s, L):
                    s.leave_days += 1
        u = in_use(L)
        for s in L:
            if s is u:
                continue
            if s.leaving and s.leave_days >= LEAVE_DELETE_AT:
                gone.append(s)
                events.append((dev.name, "delete-left", s.session_id.hex()))
            elif s.quiet_days is not None and s.quiet_days >= DELETE_AT:
                gone.append(s)
                events.append((dev.name, "delete-quiet", s.session_id.hex()))
            elif s.quiet_days is not None and s.quiet_days >= RETIRE_AT and not s.rule2_retired:
                s.rule2_retired = True
                s.status = "retired"
                events.append((dev.name, "retire", s.session_id.hex()))
    return gone


# --- rule 4: the setup goes again -----------------------------------------------------------

def step_ms(k):
    return min(SETUP_RESEND << k, DAY)


def wants_copy(x, carries_this):
    """Unanswered, started here, has carried an envelope after F, not retired by rule 2."""
    if not unanswered(x) or x.setup_frags is None or x.rule2_retired:
        return False
    n = x.carried + (1 if carries_this and KNOBS["carried_includes_this"] else 0)
    return n >= 1


def copy_due(x, carries_this, now):
    if now < x.copy_ms:
        x.copy_ms = now          # a clock read earlier than the last copy starts the time again
    n = x.carried + (1 if carries_this else 0)
    dt = now - x.copy_ms
    t = dt >= step_ms(x.step) if KNOBS["time_at_least"] else dt > step_ms(x.step)
    return n >= SETUP_RESEND_ENVELOPES << x.step or t


def after_copy(x, carries_this, now):
    """k becomes the first step above it whose number of envelopes isn't reached yet."""
    n = x.carried + (1 if carries_this else 0)
    k = x.step + 1
    while n >= SETUP_RESEND_ENVELOPES << k:
        k += 1
    x.step = k
    x.copy_ms = now
