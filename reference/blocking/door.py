"""The rule of M5c-blocking.md §3.4 (claude/m5c 814ce468), from §3.1, §3.3, §3.4 and §3.6 and the
brief's "One change to the spec" alone: from a set of V's ops to an answer for each key.

An op is (t, id, kind, *args), t in whole ms, id unique (two devices may write the same thing:
two ops). The answer is a function of the set: ops are taken in the order (t, id), duplicates
(same id) once.

    ("came", account, key)        an account came in by a key
    ("block", account, person)    V blocked it; person = the record (3.5: "This is Tom" puts a
                                  second account into the same record)
    ("unblock", person)           ends the record's blocks, and their words
    ("word", account)             V's word "Does this one keep coming back?" yes / "This is Tom"
    ("takeback", word_id)         takes that word back
    ("open_now",)                 "Open now" (public copies)
    ("let_members", group)        "Let members write to me again"
    ("wrote", account)            V has written to the account alone

Keys: ("given", copy), ("public", copy), ("group", group), ("intro", friend).

Answers: ("in",), ("plain", until) for an introduction that doesn't count (the newcomer is one whom
nobody introduced), ("trickle", every) for a public copy whose door remembers: strangers one by
one, ("wait", until) for a shut door, ("new key",) for a dead key. For a group: ("new key", except)
with the accounts V has written to alone.

Readings (each a field of Readings; the defaults are mine):
- came: an account came "after" a word if its last arrival is after it ("last", the only reading
  under which law 4 holds), or its first one ("first").
- table: 2^(-d/30) in 2^-30, rounded to nearest ("round") or down ("floor").
- line: between two days, the drop is rounded down, so the factor is rounded up ("drop_floor",
  what Rust's integer division and Python's agree on), or the factor is rounded down
  ("value_floor", Python's // on a negative slope).
- halve_then_12: 12 times the halved w ("halve_first"), or the halving of 12 w ("times_first",
  which overflows i64 at 60 days).
- door_scope: a word shuts the public copies that its person's accounts came by ("person"), its
  own account's only ("account"), or all public copies ("all").
- chain: every word counts in the chain ("all"), or only words about somebody who came by a
  public copy ("public").
- open_now: ends the running times only, the door still remembers ("times"), or also the memory
  ("memory").
- unblock_given: an unblock opens a given key again ("revives"), or a given key stays dead for
  good ("for_good").
- came: also "public_before": the account's last arrival by a public copy before the word, and
  a word without one isn't in the chain (rule.py).
- door_scope: also "used": every public copy that an account with a word came by (rule.py).
- intro_count: also "came_after_word": a year if the account came by the friend after an earlier
  word on the friend's introductions (rule.py).
- came_tie, shift, trickle, open_tie: see Readings.
- intro_count: "the second time" is a word about another blocked person than an earlier one
  ("person"), or any later word ("word"). Every word has a rest of its own, so a further word
  can only lengthen one (law 5).
"""
from __future__ import annotations

import os
from dataclasses import dataclass, replace

MS = 1
HOUR = 3_600_000
DAY = 24 * HOUR
DOOR_FIRST = 2 * HOUR
DOOR_FACTOR = 12
DOOR_MAX = 60 * DAY
DOOR_HALF_DAYS = 30
INTRO_REST_FIRST = 90 * DAY
INTRO_REST_LATER = 365 * DAY
TRICKLE_MAX = DAY


@dataclass(frozen=True)
class Readings:
    # Defaults: what "Exactly" in §3.4 says (97f676f3). My first readings (814ce468) in comments.
    came: str = "public_before"   # first: "last"
    table: str = "round"
    line: str = "drop_floor"
    halve_then_12: str = "halve_first"
    door_scope: str = "used"      # first: "person"
    chain: str = "all"
    open_now: str = "times"
    unblock_given: str = "revives"
    intro_count: str = "came_after_word"   # first: "person"
    came_tie: str = "ge"          # came at the very ms of an earlier word: after it; first: "strict"
    shift: str = "before"         # halve by whole 30 days before the table; first: "after"
    trickle: bool = False         # "while the door remembers ... one by one": not in "Exactly"
    open_tie: str = "later_time"  # only an Open now later than the word ends it; first: "position"
    # also "id" (door_time.py): an Open now (or Let members) that has come ends exactly the words
    # whose op id is below its own, whatever the times
    # words of the same ms: those earlier in the order of the accounts' ids are "before it"
    # ("order", Exactly), or none is ("skip")
    same_ms: str = "order"
    # ... and that order among words of the same ms (also for a friend's rests): the accounts'
    # ids ("account", Exactly), or the op ids ("id", orch 2026-12-31: the order in which V's
    # devices said them)
    same_ms_by: str = "account"
    # friends, groups, and which public copies lead to the door: any standing word ("all", as
    # rule.py), or only a "word" as Exactly defines it, of an account that came by a public copy
    # at or before it ("public")
    fg_words: str = "all"
    # the answer at `now` from the whole set, "whatever the times are" (Exactly, for given keys;
    # a public copy "from the first word on"), or from the ops up to `now` only ("upto")
    times: str = "whole"
    # door_time.py: an account came "after" an earlier word if its Came is at or after the word's
    # time ("time"), or also if the Came's op counter is at least the word's ("counter": two ops of
    # the same counter, or a Came of a higher one, can't be from before a word whose maker had seen
    # them). Op ids are then (counter, device, ...)
    came_after: str = "time"
    # with knew: words that hadn't seen each other are in the chain's order by their times
    # ("order"), or each gives the other a term, to a fixed point ("both")
    concurrent: str = "order"
    # a friend's rests, "from the second time on": the account came by the friend after an
    # earlier word if that Came (at or before its own word) is at or after the word's time
    # ("time"), or also if its counter is at least the word's ("counter_any", rule 3 for rests)
    intro_after: str = "time"
    # which public Cames of a blocked account count as "at or before" its word (for whether the
    # word is one at the door, and for rule 3): those at or before the word's time ("time"); also
    # those whose op id is below the word's block's (orch's cure A, "id_below"); every Came of the
    # account, whatever its time (cure B, "any"). A Came that counts so has the word's time at most.
    # The same for the Cames by a friend in "again" of a friend's rests
    came_before_block: str = "time"


TEXT = Readings()


def _iroot_floor(n, k):
    """floor(n ** (1/k)) for integers."""
    x = 1 << ((n.bit_length() + k - 1) // k)
    while True:
        y = ((k - 1) * x + n // x ** (k - 1)) // k
        if y >= x:
            break
        x = y
    while x ** k > n:
        x -= 1
    while (x + 1) ** k <= n:
        x += 1
    return x


def table(kind="round"):
    """T[d] = 2^30 * 2^(-d/30) = 2^((900 - d)/30), d = 0..30, exactly rounded."""
    out = []
    for d in range(31):
        n = 1 << (900 - d)
        f = _iroot_floor(n, 30)
        if kind == "round" and (2 * f + 1) ** 30 <= n << 30:   # (f + 1/2)^30 <= n
            f += 1
        out.append(f)
    return out


_TABLES = {k: table(k) for k in ("round", "floor")}


def factor(dt, cfg=TEXT):
    """2^(-dt / 30 days) in 2^-30, and the number of whole 30-day halvings."""
    assert dt >= 0
    T = _TABLES[cfg.table]
    k, r = divmod(dt, DOOR_HALF_DAYS * DAY)
    d, fr = divmod(r, DAY)
    if cfg.line == "drop_floor":
        f = T[d] - ((T[d] - T[d + 1]) * fr) // DAY
    else:
        f = T[d] + ((T[d + 1] - T[d]) * fr) // DAY          # floors toward -inf: rounds down
    return f, k


def halve(w, dt, cfg=TEXT, times=1):
    f, k = factor(dt, cfg)
    if cfg.shift == "before":
        return times * (((w >> min(k, 63)) * f) >> 30)
    if cfg.halve_then_12 == "halve_first":
        return times * ((w * f) >> (30 + k))
    return (times * w * f) >> (30 + k)


_OVERLAY = tuple(tuple(p.split("=", 1)) for p in os.environ.get("HP_DOOR_CFG", "").split(",") if p)


def _overlay(cfg):
    """HP_DOOR_CFG="field=value,...": readings laid over whatever a caller gives (experiments)."""
    return replace(cfg, **dict(_OVERLAY)) if _OVERLAY else cfg


def answer(ops, now, cfg=TEXT, knew=None):
    """{key: answer} for every key that some op names, at the time `now` (ms).

    knew (door_time.py, a test of knowledge vectors): knew(a, b) says whether the maker of op a
    had seen op b. With it, the chain is in an order that keeps it (and else the times), a word's
    terms are all words before it in that order, an account came "after" a word unless the word's
    maker had seen its Came, and an Open now or a Let members ends exactly the words its maker had
    seen."""
    cfg = _overlay(cfg)
    seen, L = set(), []
    for o in sorted(ops, key=lambda o: (o[0], o[1])):
        if o[1] in seen:
            continue
        seen.add(o[1])
        if o[0] <= now or cfg.times == "whole":
            L.append(o)
    pos = {o[1]: i for i, o in enumerate(L)}
    # blocks that stand: no unblock of their person after them
    unblocks = [(pos[o[1]], o[3]) for o in L if o[2] == "unblock"]
    person_of, blocked_at = {}, {}
    for o in L:
        if o[2] == "block":
            if not any(p > pos[o[1]] and who == o[4] for p, who in unblocks):
                person_of[o[3]] = o[4]
                blocked_at.setdefault(o[3], o[0])
    taken = {o[3] for o in L if o[2] == "takeback"}
    # a word counts if not taken back and its account is blocked by a block before it
    words = [o for o in L if o[2] == "word" and o[1] not in taken and o[3] in person_of
             and blocked_at[o[3]] <= o[0]]
    came, came_ids = {}, {}
    for o in L:
        if o[2] == "came":
            came.setdefault(o[3], []).append((o[0], o[4]))
            came_ids.setdefault(o[3], []).append((o[0], o[4], o[1]))
    keys = {o[4] for o in L if o[2] == "came"}
    out = {}

    def keys_of(acc):
        return {k for _, k in came.get(acc, [])}

    def accounts_of(person):
        return {a for a, p in person_of.items() if p == person}

    ever = {o[3] for o in L if o[2] == "block"}
    # given keys
    for k in keys:
        if k[0] == "given":
            who = person_of if cfg.unblock_given == "revives" else ever
            dead = any(k in keys_of(a) for a in who)
            out[k] = ("new key",) if dead else ("in",)
    # the door: the chain of words
    def pubs(w):
        """(time, id) of the public Cames that count as at or before word w."""
        acc, t, wid = w[3], w[0], w[1]
        out = []
        for ct, k, i in came_ids.get(acc, []):
            if k[0] != "public":
                continue
            if ct <= t or cfg.came_before_block == "any" or (
                    cfg.came_before_block == "id_below" and tuple(i[:2]) < tuple(wid[:2])):
                out.append((min(ct, t), i))
        return out

    def pub_before(w):
        cs = [c for c, _ in pubs(w)]
        return max(cs) if cs else None

    chain = [w for w in words if (cfg.chain == "all" and cfg.came != "public_before")
             or (cfg.came == "public_before" and pub_before(w) is not None)
             or (cfg.came != "public_before" and any(k[0] == "public" for k in keys_of(w[3])))]
    def ms_key(w):
        return (w[0], str(w[3]), w[1]) if cfg.same_ms_by == "account" else (w[0], w[1])

    chain.sort(key=ms_key)
    if knew is not None:                      # a linear extension of "had seen", else by time
        rest, ordered = list(chain), []
        while rest:
            free = [w for w in rest if not any(knew(w[1], v[1]) for v in rest if v is not w)]
            nxt = free[0] if free else rest[0]
            ordered.append(nxt)
            rest.remove(nxt)
        chain = ordered
    if cfg.fg_words == "public":
        fg = [w for w in words if pub_before(w) is not None]
    else:
        fg = words
    used_pub = {k for w in words for k in keys_of(w[3]) if k[0] == "public"}
    if cfg.fg_words == "public":
        used_pub = {k for w in fg for k in keys_of(w[3]) if k[0] == "public"}
    ws = []                                   # (t, id, w, the public copies it shuts)
    cids = []
    for i, wo in enumerate(chain):
        t, acc = wo[0], wo[3]
        arr = [c for c, _ in came.get(acc, [])]
        if cfg.came == "public_before":
            c = pub_before(wo)
            cid = max((i for ct, i in pubs(wo) if ct == c), default=None) if c is not None else None
        elif not arr:
            c = None
        else:
            c = max(arr) if cfg.came == "last" else min(arr)
        cids.append(cid if cfg.came == "public_before" else None)
        best = 0
        for (tj, wjid, wj, _) in ws:
            if knew is None and (tj > t or (tj == t and cfg.same_ms == "skip")):
                continue
            after = c is not None and (c >= tj if cfg.came_tie == "ge" else c > tj)
            if cfg.came_after == "counter" and c is not None and not after:
                after = cid[0] >= wjid[0]
            if cfg.came_after == "counter_any" and c is not None and not after:
                after = max(i[0] for _, i in pubs(wo)) >= wjid[0]
            times = DOOR_FACTOR if after else 1
            if knew is not None and c is not None:
                cid_ = max(i for ct, i in pubs(wo) if ct == c)
                times = 1 if knew(wjid, cid_) else DOOR_FACTOR
            best = max(best, halve(wj, max(0, t - tj), cfg, times))
        w = min(DOOR_MAX, max(DOOR_FIRST, best))
        if cfg.door_scope == "used":
            accs = None
        elif cfg.door_scope == "person":
            accs = accounts_of(person_of[acc])
        elif cfg.door_scope == "account":
            accs = {acc}
        else:
            accs = None
        if cfg.door_scope == "used":
            shut = used_pub
        elif accs is None:
            shut = {k for k in keys if k[0] == "public"}
        else:
            shut = {k for a in accs for k in keys_of(a) if k[0] == "public"}
        ws.append((t, wo[1], w, shut))
    if knew is not None and cfg.concurrent == "both":
        W = [x[2] for x in ws]
        changed = True
        while changed:
            changed = False
            for i in range(len(ws)):
                best = 0
                for j in range(len(ws)):
                    if j == i or knew(ws[j][1], ws[i][1]):
                        continue                  # j had seen i: j comes after it
                    times = 1 if cids[i] is None or knew(ws[j][1], cids[i]) else DOOR_FACTOR
                    best = max(best, halve(W[j], abs(ws[i][0] - ws[j][0]), cfg, times))
                new = min(DOOR_MAX, max(DOOR_FIRST, best))
                if new > W[i]:
                    W[i], changed = new, True
        ws = [(t, i_, W[n], sh) for n, (t, i_, _, sh) in enumerate(ws)]
    opens = [pos[o[1]] for o in L if o[2] == "open_now"]
    # 97f676f3: the door remembers a comeback while the largest w of all words at the door, each
    # halved by the time since, is 2 hours or more, open or not; Open now doesn't change that
    out["remembers"] = any(t <= now and halve(w, now - t, cfg) >= DOOR_FIRST for (t, _, w, _) in ws)
    for k in keys:
        if k[0] != "public":
            continue
        until, mem = None, 0
        for (t, wid, w, shut) in ws:
            if k not in shut:
                continue
            # "until the first Open now after t, if that comes sooner": one that has come by now
            if cfg.open_tie == "position":
                ended = any(p > pos[wid] and L[p][0] <= now for p in opens)
            elif cfg.open_tie == "id":
                ended = any(L[p][1] > wid and L[p][0] <= now for p in opens)
            else:
                ended = any(t < L[p][0] <= now for p in opens) if knew is None else \
                    any(knew(L[p][1], wid) for p in opens)
            if not ended and t <= now < t + w:
                until = max(until or 0, t + w)
            if t <= now and not (ended and cfg.open_now == "memory"):
                mem = max(mem, halve(w, now - t, cfg))
        first = min((w[0] for w in (fg if cfg.fg_words == "public" else words)
                     if k in keys_of(w[3])), default=None)
        if cfg.times == "whole" and (first is None or first > now):
            until, mem = None, 0              # "leads to the door from the first word on"
        if until is not None:
            out[k] = ("wait", until)
        elif cfg.trickle and mem >= DOOR_FIRST:
            out[k] = ("trickle", min(mem, TRICKLE_MAX))
        else:
            out[k] = ("in",)
    # groups
    wrote = {o[3] for o in L if o[2] == "wrote"}
    for k in keys:
        if k[0] != "group":
            continue
        lets = [pos[o[1]] for o in L if o[2] == "let_members" and o[3] == k[1]]
        if cfg.open_tie == "position":
            closed = any(k in keys_of(w[3]) and not any(p > pos[w[1]] for p in lets) for w in fg)
        elif cfg.open_tie == "id":
            closed = any(k in keys_of(w[3]) and not any(L[p][1] > w[1] and L[p][0] <= now for p in lets)
                         for w in fg)
        else:
            # 97f676f3: a Let in the same ms counts as before the word ("ties go against the one
            # who comes back"); 3017f557 had "at or after"
            closed = any(k in keys_of(w[3]) and not any(
                (L[p][0] > w[0]) if knew is None else knew(L[p][1], w[1]) for p in lets) for w in fg)
        out[k] = ("new key", frozenset(wrote)) if closed else ("in",)
    # introductions. A blocked friend's are void, by whatever way that friend came (law 2's
    # exception), also when nobody has come by them yet
    for a in person_of:
        keys.add(("intro", a))
    for k in keys:
        if k[0] != "intro":
            continue
        friend = k[1]
        if friend in person_of:
            out[k] = ("new key",)
            continue
        hits = sorted((w for w in fg if k in keys_of(w[3])), key=ms_key)
        until = None
        for w in hits:
            # "for a year from the second time on": a year if an earlier word (about another
            # person, or any earlier word) stands; every word has a rest of its own
            if cfg.intro_count == "came_after_word":
                # the Cames by the friend that count as at or before the word: by time, and with
                # the cures as for the door (B: every one, its time taken as the word's at most)
                fc = [(min(ct, w[0]), i) for ct, q, i in came_ids.get(w[3], []) if q == k and (
                    ct <= w[0] or cfg.came_before_block == "any" or (
                        cfg.came_before_block == "id_below" and tuple(i[:2]) < tuple(w[1][:2])))]
                cs = [c for c, _ in fc]
                c = max(cs) if cs else -1
                me = hits.index(w)
                again = any(c >= h[0] for h in hits[:me])
                if cfg.intro_after == "counter_any" and not again:
                    cn = [i[0] for _, i in fc]
                    again = bool(cn) and any(max(cn) >= h[1][0] for h in hits[:me])
            elif cfg.intro_count == "person":
                again = any(h[0] < w[0] and person_of[h[3]] != person_of[w[3]] for h in hits)
            else:
                again = any((h[0], h[1]) < (w[0], w[1]) for h in hits)
            end = w[0] + (INTRO_REST_LATER if again else INTRO_REST_FIRST)
            if w[0] <= now < end:
                until = max(until or 0, end)
        out[k] = ("plain", until) if until is not None else ("in",)
    return out


RANK = {"in": 0, "plain": 1, "trickle": 2, "wait": 3, "new key": 4}


def closed_at_least(a, b):
    """Is answer a at least as closed as answer b? (For "remembers": True is the closer one.)"""
    if isinstance(a, bool):
        return a >= b
    if RANK[a[0]] != RANK[b[0]]:
        return RANK[a[0]] > RANK[b[0]]
    if a[0] in ("plain", "wait", "trickle"):
        return a[1] >= b[1]
    if a[0] == "new key" and len(a) > 1 and len(b) > 1:
        return a[1] <= b[1]                  # fewer exceptions
    return True
