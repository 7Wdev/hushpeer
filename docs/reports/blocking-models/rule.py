"""The whole rule of who comes in by V's link (docs/spec/M5c-blocking.md, section 3), as one small program, and the laws it has to keep.

V's devices work it out from a set of ops, so there is no state of its own to go wrong. Times are whole milliseconds, and nothing
here uses floating point, so every device gets the same. The product is crates/hp-identity/src/door.rs.
  ("in", t, who, key)    somebody came in; key = ("given" | "public" | "group" | "friend", which one)
  ("block", t, who)      V blocked them                 ("word", t, who)   ... and said "this one keeps coming back"
  ("undo", t, who)       V took it back                 ("open", t, key)   "Open now": all public links (None), or a group
A made-up key opens nothing and never becomes an op. The friend of ("friend", n) is account 100 + n.

  python rule.py             tries the laws on small histories and many larger ones, on several cores; under a minute
  python rule.py vectors     prints the vectors of crates/hp-identity/tests/vectors/door.kat
"""
import itertools, multiprocessing as mp, random, sys

HOUR = 3_600_000; DAY = 24 * HOUR
FIRST, FACTOR, MOST, HALF, REST = 2 * HOUR, 12, 60 * DAY, 30 * DAY, (90 * DAY, 365 * DAY)
FADE = [round(2**30 * 2 ** (-d / 30)) for d in range(31)]                             # a table in the product

def halved(w, gap):
    """w, halved for every 30 days of the gap; between two days on a straight line."""
    k, rest = divmod(gap, HALF); d, part = divmod(rest, DAY)
    return ((w >> min(k, 63)) * (FADE[d] - (FADE[d] - FADE[d + 1]) * part // DAY)) >> 30

def work_out(ops):
    came, undo, opened = {}, {}, {}
    for o in ops:
        if o[0] == "in": came.setdefault(o[2], set()).add((o[1], o[3]))               # every key that this account has used
        elif o[0] == "undo": undo[o[2]] = max(o[1], undo.get(o[2], -1))
        elif o[0] == "open": opened.setdefault(o[2], set()).add(o[1])
    void = {("friend", o[2] - 100) for o in ops if o[0] in ("block", "word") and undo.get(o[2], -1) < o[1] and o[2] > 100}    # a blocked friend's
    said = {(o[1], str(o[2]), o[2], o[0]) for o in ops if o[0] in ("block", "word") and undo.get(o[2], -1) < o[1] and o[2] in came}
    dead, used, friends, words = set(), {}, {}, []
    for t, name, a, what in sorted(said):
        for k in {k for _, k in came[a]}:
            if k[0] == "given": dead.add(k)                                           # a key that a blocked one has used is dead
            elif what == "word" and k[0] == "friend": friends.setdefault(k, []).append((t, max([c for c, q in came[a] if q == k and c <= t], default=-1)))
            elif what == "word": used.setdefault(k, []).append(t)
        public = [c for c, k in came[a] if k[0] == "public" and c <= t]
        if what == "word" and public: words.append((t, max(public)))
    w = []
    for n, (t, c) in enumerate(words):                                                # 12 times the longest that he came back after
        w.append(min(MOST, max([FIRST] + [(FACTOR if c >= words[j][0] else 1) * halved(w[j], t - words[j][0]) for j in range(n)])))
    shut = [(t, min([t + x] + [o for o in opened.get(None, ()) if o > t]), x) for (t, _), x in zip(words, w)]
    rest = {k: [(t, t + REST[any(c >= t2 for t2, _ in v[:n])]) for n, (t, c) in enumerate(v)] for k, v in friends.items()}
    closed = {k for k, v in used.items() if k[0] == "group" and max(v) >= max(opened.get(k, [-1]))}
    return dead | closed | void, rest, {k: min(v) for k, v in used.items()}, shut

def answer(state, key, now):
    """What V's device says to somebody who comes by this key: "in", "wait" or "new key"."""
    dead, rest, used, shut = state
    if key in dead: return "new key"
    if key[0] == "friend": return "new key" if any(a <= now < b for a, b in rest.get(key, ())) else "in"
    return "wait" if key[0] == "public" and used.get(key, now + 1) <= now and any(a <= now < b for a, b, _ in shut) else "in"

def remembers(state, now):
    """Whether the door still remembers a comeback. Whoever comes in as a stranger then introduces nobody."""
    return any(t <= now and halved(w, now - t) >= FIRST for t, _, w in state[3])

KEYS = [("given", 1), ("public", 1), ("public", 2), ("friend", 1), ("group", 1)]
ms = lambda days: round(days * DAY)
NOW = [ms(d) for d in (0.0, .05, .5, 1.2, 14.0, 45.0, 80.0, 130.0, 300.0, 500.0)]
OPEN = {"in": 2, "wait": 1, "new key": 0}

def laws(hist, rng):
    """hist: per person (key, when they came, what V did, how much later). Returns the name of a broken law, or None."""
    ops = []
    for a, (k, t, what, d) in enumerate(hist):
        ops.append(("in", ms(t), a, k))
        if what: ops.append((what, ms(t + d), a))
    void = rng.random() < .1
    if void: ops.append(("block", ms(3), 101))                                        # the friend themselves is blocked
    s = work_out(ops); o2 = ops * 2; rng.shuffle(o2)
    if work_out(o2) != s: return "any order, also twice, gives the same door"
    words = [o for o in ops if o[0] == "word"]; blocks = [o for o in ops if o[0] == "block" and o[2] < 100]; extra = [o for o in ops if o[2] == 101]
    for k in KEYS + [("given", 9), ("public", 9), ("friend", 9)]:
        hit = [o for o in words if hist[o[2]][0] == k]; own = [o for o in blocks if hist[o[2]][0] == k]
        for now in NOW:
            a = answer(s, k, now)
            if k == ("friend", 1) and void:
                if a != "new key": return "a blocked friend's introductions don't count"
                continue
            if a != "in" and not hit and not (own and k[0] == "given"): return "a key that no blocked one has used is always open"
            if k[0] == "given" and (hit or own) and a != "new key": return "a given key is dead from the block on, whoever else has it"
            if k[0] == "friend":
                want = any(o[1] <= now < o[1] + (365 if any(p[1] <= ms(hist[o[2]][1]) for p in hit if p != o) else 90) * DAY for o in hit)
                if want != (a == "new key"): return "a friend rests 90 days, and a year if somebody comes by them after a word"
            if a == "wait" and k[0] != "public": return "only a public link ever makes anybody wait"
            if a == "wait" and now > max(o[1] for o in words) + MOST: return "nobody waits longer than the most"
            if remembers(s, now) and not words: return "the door remembers nothing but words"
    def opens(more): return any(remembers(more, now) < remembers(s, now) or any(OPEN[answer(more, k, now)] > OPEN[answer(s, k, now)] for k in KEYS) for now in NOW)
    for o in words + blocks + extra:
        less = work_out([x for x in ops if x != o]); back = work_out(ops + [("undo", o[1] + 1, o[2])])
        if back != less: return "taking a word back leaves nothing of it"
        for now in NOW:
            if now >= o[1] and remembers(s, now) < remembers(less, now): return "one more word never makes the door forget"
            for k in KEYS:
                if now >= o[1] and OPEN[answer(s, k, now)] > OPEN[answer(less, k, now)]: return "one more word never opens anything"
        if opens(work_out(ops + [(rng.choice(("word", "block")), o[1] + ms(rng.choice((.001, 1, 20))), o[2])])): return "the same word from a second device never opens anything"
    for a, (k, t, what, d) in enumerate(hist):                    # newcomers: the same account by another key, and silent friends of his
        for k2 in KEYS:
            for who in (a, 90):
                if opens(work_out(ops + [("in", ms(rng.choice((0.0, t, t + .02, t + 5))), who, k2)])): return "nothing that a newcomer does opens anything"
    if words:
        t = max(o[1] for o in words) + 1; opened = work_out(ops + [("open", t, None)])
        if remembers(opened, t + 9) != remembers(s, t + 9) or any(answer(opened, k, t + 9) == "wait" for k in KEYS): return "'Open now' opens every public link, and the door remembers as before"
        g = work_out(ops + [("open", t, ("group", 1))])
        if answer(g, ("group", 1), t + 9) != "in": return "V can let a group's members write again"
    return None

PEOPLE = [(k, t, w, d) for k in KEYS for t in (0.0, 1.0, 13.0, 60.0) for w, d in ((None, 0), ("block", .04), ("word", .04), ("word", 20.0))]
def small(i):
    rng = random.Random(i); n = 0; bad = {}
    for b in PEOPLE:
        for c in ([None] + PEOPLE):
            h = [PEOPLE[i], b] + ([c] if c else [])
            if c and rng.random() > .35: continue
            n += 1; x = laws(h, rng)
            if x: bad.setdefault(x, h)
    return n, bad
def large(seed):
    rng = random.Random(seed); n = 0; bad = {}
    for _ in range(700):
        h = [(rng.choice(KEYS), rng.choice((0, .01, .5, 3, 13, 40, 90, 200)) * rng.random(), rng.choice((None, "block", "word", "word")), rng.choice((.001, .04, 1, 30)) * rng.random()) for _ in range(rng.randrange(4, 9))]
        n += 1; x = laws(h, rng)
        if x: bad.setdefault(x, h)
    return n, bad

def vectors():
    """Histories with everything in them, and what each key gets at ten moments: i = in, w = wait, n = new key."""
    rng = random.Random(20261230); keys = KEYS + [("given", 9), ("friend", 9)]; name = lambda k: "%s:%d" % k if k else "all"
    print("# hp-identity door vectors (docs/spec/M5c-blocking.md, 3.4): python rule.py vectors > door.kat. Times in ms.")
    print("# friend:n is account 100 + n. After a history: one line for each moment, with 1 if the door remembers, and the answers for", " ".join(map(name, keys)))
    for _ in range(300):
        ops = []; span = rng.choice((1, 20, 90, 500))
        for a in range(1, rng.randrange(2, 10)):
            t = span * rng.random()
            for _ in range(rng.choice((1, 1, 1, 2))): ops.append(("in", ms(t + rng.choice((0, 0, 3)) * rng.random()), a, rng.choice(KEYS + KEYS[1:3] * 2)))
            for _ in range(rng.choice((0, 1, 1, 1, 2))): ops.append((rng.choice(("block", "word", "word")), ms(t + rng.choice((.002, 1, 30)) * rng.random()), a))
            if rng.random() < .1: ops.append(("undo", ms(t + 9 * rng.random()), a))
        if rng.random() < .1: ops.append((rng.choice(("block", "word")), ms(span * rng.random()), 101))
        for _ in range(rng.choice((0, 0, 0, 1, 2))): ops.append(("open", ms(span * rng.random()), rng.choice((None, None, ("group", 1)))))
        rng.shuffle(ops); print()
        for o in ops: print(*(name(x) if x is None or type(x) is tuple else x for x in o))
        s = work_out(ops); ends = [x[1] for x in s[3]]; now = sorted({ms(span * 1.3 * rng.random()) for _ in range(8)} | {x for b in rng.sample(ends, min(1, len(ends))) for x in (b - 1, b)})
        for n in now: print("at", n, int(remembers(s, n)), "".join(answer(s, k, n)[0] for k in keys))

if __name__ == "__main__":
    if sys.argv[1:] == ["vectors"]: vectors(); sys.exit()
    with mp.Pool(max(1, min(10, mp.cpu_count() - 4))) as p:
        a = p.map(small, range(len(PEOPLE)), 1); b = p.map(large, range(60), 1)
    bad = {}
    for _, x in a + b: 
        for k, v in x.items(): bad.setdefault(k, v)
    print(f"{sum(n for n, _ in a)} small histories (all with one or two people, a third of those with three) and {sum(n for n, _ in b)} larger ones")
    for k, h in bad.items(): print("BROKEN:", k, "\n   ", h)
    print("all laws hold" if not bad else f"{len(bad)} laws broken"); sys.exit(bool(bad))
