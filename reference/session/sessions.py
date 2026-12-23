"""M1b §3.7: which session a device sends in, and when one goes (rules 1-6).

Written from the spec text of `claude/m1b-long-silence` 1235dba only. Every place where the text
leaves two readings is a knob here, named after its question in reference/QUESTIONS.md
(Q-SES-1 ...), so that the reading the spec settles on can be switched on without a rewrite.

The functions work on the harness's `Session` objects (harness.py) and never draw randomness.
A session has, besides its ratchet state `st`:

- `mine`: this device started it (a script `setup`, or a renewal of rule 6);
- `renewal`: `session.renewal` (M5a §7.7);
- `created_seq`, `last_dec_seq`: the device's event counter at its creation and at the last
  message that opened in it (None: never heard);
- `quiet_days`: `session.quiet_days`, None while not counting;
- `leaving`, `leave_days`: rule 3 (Q-SES-5: not a column of M5a §7.7);
- `spk_gen`: which prekey record of the peer its setup named (rule 6, a newer prekey).
"""

DAY = 24 * 3600 * 1000
SESSION_RETIRE_AFTER_DAYS = 7        # SESSION_RETIRE_AFTER, 7 d
SKIPPED_KEY_LIFETIME_DAYS = 30       # SKIPPED_KEY_LIFETIME, 30 d
BUNDLE_MAX_LIFETIME_DAYS = 3         # BUNDLE_MAX_LIFETIME, 72 h
MAX_SKIPPED_KEYS = 2000
NS_DUE = MAX_SKIPPED_KEYS // 2       # rule 6: Ns = MAX_SKIPPED_KEYS / 2

# Readings (see reference/QUESTIONS.md, Q-SES-*)
KNOBS = {
    # Q-SES-7: the first tick ever (no session_day row) counts nothing and only sets last_ms.
    "first_tick_counts": False,
    # Q-SES-6: a session retires at the (days + 1)-th counted day ("retired on the 8th").
    "retire_at": SESSION_RETIRE_AFTER_DAYS + 1,
    "delete_at": SKIPPED_KEY_LIFETIME_DAYS + 1,
    "leave_delete_at": BUNDLE_MAX_LIFETIME_DAYS + 1,   # "at the 4th tick that counts"
    # Q-SES-12: once back in the old session, PN + Ns caps it while a newer own session that was
    # never answered exists (any status); False: only while that session is not retired.
    "back_cap_while_retired": True,
}


def heard(s):
    return s.last_dec_seq is not None


def recency(s):
    """Rule 6, "which one is used then": the session the peer was heard in last. A session this
    device started counts from its creation (Q-SES-11), or a new one would never be used."""
    r = s.last_dec_seq or 0
    if s.mine:
        r = max(r, s.created_seq)
    return r


def send_session(L):
    """Rules 1, 4 and 6: the session to send in, among those that are not retired or leaving."""
    cands = [s for s in L if s.status != "retired" and not s.leaving]
    if not cands:
        return None
    if any(s.renewal for s in L):                       # "with a renewal in play"
        return max(cands, key=lambda s: (recency(s), s.created_seq))
    decrypted = [s for s in cands if heard(s)]
    if len(decrypted) >= 2:
        return min(decrypted, key=lambda s: s.session_id)  # C5
    if decrypted:
        return max(decrypted, key=lambda s: s.last_dec_seq)
    return max(cands, key=lambda s: s.created_seq)


def back_in_old(s, L):
    """Rule 6, "an answer in the old session": s is sent in while a newer session that this device
    started was never answered."""
    for n in L:
        if n is s or not n.mine or heard(n) or n.created_seq <= s.created_seq:
            continue
        if n.status == "retired" and not KNOBS["back_cap_while_retired"]:
            continue
        return True
    return False


def due(s, L):
    """Rule 6, "when": Ns >= MAX_SKIPPED_KEYS / 2; a new session until its first answer, and the
    old one gone back to, run to PN + Ns = MAX_SKIPPED_KEYS."""
    ec = s.st.ec
    if (s.mine and not heard(s)) or back_in_old(s, L):
        return ec["PN"] + ec["Ns"] >= MAX_SKIPPED_KEYS
    return ec["Ns"] >= NS_DUE


def leave_choice(L):
    """Rule 3, "which one": never heard in first (Q-SES-10: oldest created first), then the one heard
    in longest ago; never the newest (by creation)."""
    newest = max(L, key=lambda s: s.created_seq)
    rest = [s for s in L if s is not newest]
    return min(rest, key=lambda s: (1, s.last_dec_seq) if heard(s) else (0, s.created_seq))


def set_leaving(L, events, who):
    if len(L) < 3:
        return
    c = leave_choice(L)
    for s in L:
        if s.leaving and s is not c:
            s.leaving = False   # chosen again: it opened a message, so it is established again
    if not c.leaving:
        c.leaving = True
        c.leave_days = 0
        c.status = "retired"
        events.append((who, "leave", c.session_id.hex()))


def opened(s, L, events, who, v2=False):
    """A message opened in s (rule 2: it is active and its count ends; the others start one;
    rule 3: the leaving one is chosen again; in v2 the smallest stays the leaving one)."""
    s.quiet_days = None
    if s.status != "established" and not (v2 and s.leaving):
        if s.status == "retired":
            events.append((who, "established-again", s.session_id.hex()))
        s.status = "established"
    if s.leaving and not v2:
        s.leaving = False
    for x in L:
        if x is not s and x.quiet_days is None:
            x.quiet_days = 0
    if v2:
        set_leaving_v2(L, events, who)
    else:
        set_leaving(L, events, who)


def count_day(dev, now):
    """Rule 2: at most one day a day, as M5a §4.5 (B7). Returns True if this tick counted one."""
    last = dev.session_day
    if last is None:
        dev.session_day = now
        return KNOBS["first_tick_counts"]
    if now < last:
        dev.session_day = now
        return False
    if now - last >= DAY:
        dev.session_day = now
        return True
    return False


def exempt(s, snd):
    """Rule 2: a session with a lower id than the one in use, never heard in, is retired, not deleted."""
    return snd is not None and s.session_id < snd.session_id and not heard(s)


def tick(dev, groups, now, events, v2=False):
    """Rule 2 and rule 3's deletion. groups: peer -> list of sessions. Returns sessions to delete."""
    counted = count_day(dev, now)
    gone = []
    for peer, L in groups.items():
        if counted:
            for s in L:
                if s.quiet_days is not None:
                    s.quiet_days += 1
                if s.leaving:
                    s.leave_days += 1
        snd = send_session_v2(L) if v2 else send_session(L)
        lower_exempt = KNOBS["v2_lower_exempt"] if v2 else True
        for s in L:
            if s is snd:
                continue
            if s.leaving and s.leave_days >= KNOBS["leave_delete_at"]:
                gone.append(s)
                events.append((dev.name, "delete-left", s.session_id.hex()))
            elif s.quiet_days is not None and s.quiet_days >= KNOBS["delete_at"] \
                    and not (lower_exempt and exempt(s, snd)):
                gone.append(s)
                events.append((dev.name, "delete-quiet", s.session_id.hex()))
            elif s.quiet_days is not None and s.quiet_days >= KNOBS["retire_at"] and s.status != "retired":
                s.status = "retired"
                events.append((dev.name, "retire", s.session_id.hex()))
    return gone


# --- rule 6, second version (orch's proposal of 2026-12-23; not spec) ---------------------------
#
# 1. Each session has a number, max(highest number known with this peer device + 1, now in s),
#    carried in the setup (here through Harness.setup_num, a side table: F's bytes are unchanged).
# 2. In use: the greatest (number, id); never by arrival, no going back; rule 4 falls away.
# 3. Due at PN + Ns >= 1 000; while never answered, at Ns >= 2 000.
# 4. The setup goes again with a message while the session in use is unanswered: SETUP_RESEND
#    after the last time, or after V2_RESEND_ENVELOPES envelopes, whichever is first.
# 5. Three sessions: the smallest (number, id) leaves (its own count from 0); a fourth deletes the
#    smallest at once.
# 6. A newer prekey while the session in use was never answered: a new session.

V2_DUE = 1000
V2_UNANSWERED_DUE = 2000
V2_RESEND_ENVELOPES = 250
KNOBS["v2_lower_exempt"] = False   # rule 2 with numbers: no exception for a lower id


def key_v2(s):
    return (s.num, s.session_id)


def send_session_v2(L):
    cands = [s for s in L if not s.leaving]
    return max(cands, key=key_v2) if cands else None


def due_v2(s):
    ec = s.st.ec
    if not heard(s):
        return ec["Ns"] >= V2_UNANSWERED_DUE
    return ec["PN"] + ec["Ns"] >= V2_DUE


def set_leaving_v2(L, events, who):
    if len(L) < 3:
        return
    c = min(L, key=key_v2)
    if not c.leaving:
        c.leaving = True
        c.leave_days = 0
        c.status = "retired"
        events.append((who, "leave", c.session_id.hex()))
