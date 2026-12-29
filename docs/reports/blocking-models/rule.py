"""The whole rule of who comes in by V's link (docs/spec/M5c-blocking.md, section 3), as one small program, and the laws it has to keep.

V's devices work it out from a set of ops, so there is no state of its own to go wrong. Times are in days.
  ("in", t, who, key)    somebody came in; key = ("given" | "public" | "group" | "friend", which one)
  ("block", t, who)      V blocked them                 ("word", t, who)   ... and said "this one keeps coming back"
  ("undo", t, who)       V took it back                 ("open", t, key)   "Open now": all public links (None), or a group
A made-up key opens nothing and never becomes an op.

  python rule.py         tries the laws on all small histories and many larger ones, on several cores; under a minute
"""
import itertools, multiprocessing as mp, random, sys

FIRST, FACTOR, MOST, HALF, REST = 2 / 24, 12.0, 60.0, 30.0, (90.0, 365.0)

def work_out(ops):
    came, said, undo, opened = {}, {}, {}, {}
    for o in ops:
        if o[0] == "in": came.setdefault(o[2], set()).add((o[1], o[3]))               # every key that this account has used
        elif o[0] == "undo": undo[o[2]] = max(o[1], undo.get(o[2], -1e9))
        elif o[0] == "open": opened.setdefault(o[2], []).append(o[1])
        else: said[o[0], o[2]] = max(o[1], said.get((o[0], o[2]), -1e9))              # the newest counts
    said = {(what, a): t for (what, a), t in said.items() if undo.get(a, -1e9) < t and a in came}
    dead, rest, used, words = set(), {}, {}, []
    for (what, a), t in said.items():
        for k in {k for _, k in came[a]}:
            if k[0] == "given": dead.add(k)                                           # a key that a blocked one has used is dead
            elif what == "word" and k[0] == "friend": rest.setdefault(k, set()).add((t, a))
            elif what == "word": used.setdefault(k, set()).add((t, a))
        public = [c for c, k in came[a] if k[0] == "public" and c <= t]
        if what == "word" and public: words.append((t, str(a), max(public)))
    words.sort(); w = []
    for n, (t, _, c) in enumerate(words):                                             # 12 times the longest that he came back after
        w.append(min(MOST, max([FIRST] + [(FACTOR if c >= words[j][0] else 1) * w[j] * 0.5 ** ((t - words[j][0]) / HALF) for j in range(n)])))
    shut = [(t, min([t + x] + [o for o in opened.get(None, ()) if o > t])) for (t, _, _), x in zip(words, w)]
    closed = {k for k, v in used.items() if k[0] == "group" and max(t for t, _ in v) > max(opened.get(k, [-1e9]))}
    return dead | closed, {k: sorted(t for t, _ in v) for k, v in rest.items()}, {k: min(t for t, _ in v) for k, v in used.items()}, shut

def answer(state, key, now):
    """What V's device says to somebody who comes by this key: "in", "wait" or "new key"."""
    dead, rest, used, shut = state
    if key in dead: return "new key"
    if key[0] == "friend": return "new key" if any(t <= now < t + REST[min(n, 1)] for n, t in enumerate(rest.get(key, ()))) else "in"
    return "wait" if key[0] == "public" and used.get(key, 1e9) <= now and any(a <= now < b for a, b in shut) else "in"

KEYS = [("given", 1), ("public", 1), ("public", 2), ("friend", 1), ("group", 1)]
NOW = (0.0, .05, .5, 1.2, 14.0, 45.0, 80.0, 130.0, 300.0, 500.0)
OPEN = {"in": 2, "wait": 1, "new key": 0}

def laws(hist, rng):
    """hist: per person (key, when they came, what V did, when). Returns the name of a broken law, or None."""
    ops = []
    for a, (k, t, what, d) in enumerate(hist):
        ops.append(("in", t, a, k))
        if what: ops.append((what, t + d, a))
    s = work_out(ops); o2 = ops * 2; rng.shuffle(o2)
    if work_out(o2) != s: return "any order, also twice, gives the same door"
    words = [o for o in ops if o[0] == "word"]; blocks = [o for o in ops if o[0] == "block"]
    for k in KEYS + [("given", 9), ("public", 9), ("friend", 9)]:
        hit = [o for o in words if hist[o[2]][0] == k]; own = [o for o in blocks if hist[o[2]][0] == k]
        for now in NOW:
            a = answer(s, k, now)
            if a != "in" and not hit and not (own and k[0] == "given"): return "a key that no blocked one has used is always open"
            if k[0] == "given" and (hit or own) and a != "new key": return "a given key is dead from the block on, whoever else has it"
            if k[0] == "friend":
                x = sorted(o[1] for o in hit)
                want = any(t <= now < t + (90 if n == 0 else 365) for n, t in enumerate(x))
                if want != (a == "new key"): return "a friend rests 90 days, and a year from the second time on"
            if a == "wait" and k[0] != "public": return "only a public link ever makes anybody wait"
            if a == "wait" and now > max(o[1] for o in words) + MOST: return "nobody waits longer than the most"
    for o in words + blocks:
        less = work_out([x for x in ops if x != o]); back = work_out(ops + [("undo", o[1] + .001, o[2])])
        if back != less: return "taking a word back leaves nothing of it"
        for k in KEYS:
            for now in NOW:
                if now >= o[1] and OPEN[answer(s, k, now)] > OPEN[answer(less, k, now)]: return "one more word never opens anything"
    for a, (k, t, what, d) in enumerate(hist):                    # newcomers: the same account by another key, and silent friends of his
        for k2 in KEYS:
            for who in (a, 90):
                more = work_out(ops + [("in", rng.choice((0.0, t, t + .02, t + 5)), who, k2)])
                if any(OPEN[answer(more, x, now)] > OPEN[answer(s, x, now)] for x in KEYS for now in NOW): return "nothing that a newcomer does opens anything"
    if words:
        t = max(o[1] for o in words) + .001; opened = work_out(ops + [("open", t, None)])
        if any(answer(opened, k, t + .01) == "wait" for k in KEYS): return "'Open now' opens every public link"
        g = work_out(ops + [("open", t, ("group", 1))])
        if answer(g, ("group", 1), t + .01) != "in": return "V can let a group's members write again"
    for a in words:                                               # who has been told of can't come back by the same personal key
        k = hist[a[2]][0]
        if k[0] in ("given", "group") and any(answer(s, k, n) != "new key" for n in NOW): return "a used personal key is dead for good"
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

if __name__ == "__main__":
    with mp.Pool(max(1, min(10, mp.cpu_count() - 4))) as p:
        a = p.map(small, range(len(PEOPLE)), 1); b = p.map(large, range(60), 1)
    bad = {}
    for _, x in a + b: 
        for k, v in x.items(): bad.setdefault(k, v)
    print(f"{sum(n for n, _ in a)} small histories (all with one or two people, a third of those with three) and {sum(n for n, _ in b)} larger ones")
    for k, h in bad.items(): print("BROKEN:", k, "\n   ", h)
    print("all laws hold" if not bad else f"{len(bad)} laws broken"); sys.exit(bool(bad))
