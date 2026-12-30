"""Makes the messages the teacher learns from and those it judges for the reader.

    python -I make.py TEXTS lessons     frames, closers, greetings, the lessons, what is to be judged
    python -I make.py TEXTS combine N   N messages combined from passages of real ones
    python -I make.py TEXTS join        chats.tsv and chats.odds.npy, once the teachers have judged

Real messages come from TEXTS/chats (`fetch.py`), only from the half that may be learnt from, and
without those kept for the benchmark. What is written around them is in `phrases.json`.
"""

import collections
import json
import random
import re
import sys

sys.path.insert(0, __file__.rsplit("/", 1)[0] if "/" in __file__ else ".")
from texts import MARKS, RTL, key, labels, mixed, read, sealed, write

T, WHAT = sys.argv[1:3]
SOURCES = ["chatbot", "bluesky", "hebrew comments", "persian reviews", "algerian comments", "delivery tweets", "tweets"]
TEACHERS = ["small", "base"]
PHRASES = json.load(open(__file__.replace("make.py", "phrases.json"), encoding="utf8"))
JUDGED = {k for *_, k in labels()}
KEPT = {k for use, *_, k in labels() if use != "learnt"}


def messages(source):
    return open(f"{T}/chats/{source}.txt", encoding="utf8").read().split("\n")[:-1]


def pairs(first, last, every):
    """English sentences of short passages and their Arabic or Urdu translations."""
    lines = open(f"{T}/en-ar.tsv", encoding="utf8").read().split("\n")
    return [line.split("\t") for line in lines[first:last:every]]


def pool():
    """Every open real message once, but none of those judged by hand."""
    seen, out = set(JUDGED), []
    for source in SOURCES:
        for t in messages(source):
            t = MARKS.sub("", t).strip()
            if not sealed(t) and mixed(t) and (k := key(t)) not in seen:
                seen.add(k)
                out.append((source, t))
    return out


def runs(t):
    """The stretches of one script in a message."""
    out, now, side = [], [], None
    for w in t.split():
        one = 1 if RTL.search(w) else 0 if re.search(r"[A-Za-zÀ-žа-я]", w) else None
        if one is not None and side is not None and one != side and now:
            out.append((side, " ".join(now)))
            now = []
        side = side if one is None else one
        now.append(w)
    if now and side is not None:
        out.append((side, " ".join(now)))
    return out


def passages(rng):
    """Stretches of one language out of real messages: {0: left to right, 1: right to left}."""
    got = {0: set(), 1: set()}
    for t in messages("tweets") + messages("chatbot"):
        if sealed(t) or key(t) in KEPT:
            continue
        for side, s in runs(t):
            s = re.sub(r"#\S+", "", s).strip(" .,،-–—:|/*@♡\"“”'()[]🔥").strip()
            n = len(s.split())
            if 1 <= n <= 40 and len(s) > 2 and (n > 1 or rng.random() < 0.25):
                got[side].add(s)
    return {side: sorted(v) for side, v in got.items()}


def space(t):
    return re.sub(r"\s+", " ", t)


def frames(count):
    """A short order, question or remark around a passage of the other direction: its own language."""
    rng = random.Random(19)
    of = passages(rng)
    english = [r[0] for r in pairs(1, 80000, 7) if len(r) > 2 and 3 <= len(r[0].split()) <= 40]
    out = []
    for kind, f in PHRASES["frames"].items():
        rtl = f["side"]
        for _ in range(int(count * f["share"])):
            s = rng.choice(of[1 - rtl])
            if rtl and rng.random() < 0.3:
                s = rng.choice(english)
            words = s.split()
            if rng.random() < 0.45:
                s = " ".join(words[: rng.choice((1, 2, 2, 3, 3, 4, 5, 6))])
            if rtl and rng.random() < 0.25:
                s = s.lower()
            q = rng.random()
            s = f'"{s}"' if q < 0.12 else f"«{s}»" if q < 0.14 and rtl else s
            if rng.random() < 0.55:
                a = rng.choice(f["before"])
                a = a if a[-1] in ":?" else a + rng.choice(["", "", "", "", ":", ":", " :", " ."])
                t = a + " " + s
                if rng.random() < 0.12:
                    t += rng.choice([" ", "? "]) + rng.choice(f["after"])
            else:
                t = s + rng.choice([" ", " ", " ", " ", ". ", " ... ", "  - ", ", "]) + rng.choice(f["after"])
                t += rng.choice(["", "", "", "؟" if rtl else "?"])
            if rng.random() < 0.15 and not rtl:
                t = t[0].upper() + t[1:]
            if RTL.search(t) and re.search(r"[A-Za-zÀ-žа-я]", t):
                out.append((f"fr-{kind}", rtl, space(t)))
    rng.shuffle(out)
    return out


def closers(count):
    """A sentence with a wish, thanks or an exclamation of the other language beside it."""
    rng = random.Random(31)
    of = passages(rng)
    grammar = re.compile(
        r"\b(is|are|was|were|be|have|has|had|will|can|to|the|you|we|it|this|that|my|your|for|of|and|i'm|don't)\b",
        re.I,
    )
    long = {side: [s for s in v if 4 <= len(s.split()) <= 24] for side, v in of.items()}
    long[0] = [s for s in long[0] if grammar.search(s)]
    english = [r[0] for r in pairs(3, 90000, 5)]
    english = [s for s in english if 4 <= len(s.split()) <= 22]
    wishes = list(PHRASES["wishes"]["rtl"].values())
    marks = ["", "", "", "", "", "", " ❤️", " 😂", " 🙏", " 🌹", " 😍", "!", "!!", ".", "."]
    out = []
    for _ in range(count):
        if rng.random() < 0.5:
            s = rng.choice(long[0] if rng.random() < 0.75 else english)
            c, rtl = rng.choice(rng.choice(wishes)), 0
            if rng.random() < 0.12:
                c += " " + rng.choice(rng.choice(wishes))
        else:
            s = rng.choice(long[1])
            c, rtl = rng.choice(PHRASES["wishes"]["ltr"]), 1
            if rng.random() < 0.5:
                c = c.capitalize()
        e, q = rng.choice(marks), rng.random()
        j = rng.choice([" ", " ", " ", ". ", "! ", ", ", " - ", " ... ", "? "])
        t = s + j + c + e if q < 0.6 else c + e + rng.choice([" ", " ", ", ", "! ", ". "]) + s
        out.append(("cl-e" if rtl else "cl-r", rtl, space(t)))
    return out


def greetings(count):
    """A greeting with one or two words of the other language and nothing else: the greeting's."""
    rng, out = random.Random(41), []
    for _ in range(count):
        rtl = rng.randint(0, 1)
        g = rng.choice(PHRASES["greetings"]["rtl" if rtl else "ltr"])
        w = rng.choice(PHRASES["greeted"]["ltr" if rtl else "rtl"])
        e = rng.choice(["", "", "", "", "!", " ❤️", " 😊", "!!", "؟" if rtl else "?", " 🌹"])
        if rng.random() < 0.85:
            t = g + rng.choice([" ", " ", " ", ", "]) + w + e
        else:
            t = w + rng.choice([" ", ", "]) + g + e
        out.append((f"gr-{rtl}", rtl, t))
    return list(dict.fromkeys(out))


def begun(count):
    """A greeting with the first word of a sentence of the other language: a greeting says nothing
    about what comes after it, so the sentence decides."""
    rng, out = random.Random(43), []
    for _ in range(count):
        rtl = rng.randint(0, 1)
        g = rng.choice(PHRASES["greetings"]["ltr" if rtl else "rtl"])
        w = rng.choice(PHRASES["begun"]["rtl" if rtl else "ltr"])
        out.append((f"bg-{rtl}", rtl, g + rng.choice([" ", " ", " ", ", "]) + w))
    return list(dict.fromkeys(out))


def chatter(count):
    """Short lines as people write them to each other: something of the other language in a sentence,
    what somebody said, an exclamation beside a sentence. The sentence decides, or the one who
    tells it."""
    rng = random.Random(61)
    things = {0: PHRASES["things"], 1: [s for s in passages(rng)[1] if len(s.split()) <= 2]}
    said = {0: list(PHRASES["said"]["ltr"]), 1: list(PHRASES["said"]["rtl"])}
    clause = re.compile(r"\b(is|are|was|have|has|will|can|do|don't|did|i|you|we|they|he|she|it)\b", re.I)
    for c in pairs(1, 200000, 9):
        if len(c) >= 4 and 3 <= len(c[0].split()) <= 11 and clause.search(c[0]) and not RTL.search(c[0]):
            said[0].append(c[0].rstrip(" .").replace(" '", "'").replace(" ,", ",").replace(" n't", "n't"))
        if len(c) >= 4 and 3 <= len(c[2].split()) <= 11 and RTL.search(c[2]):
            said[1].append(c[2].rstrip(" ."))
    marks = [""] * 12 + ["?", "??", "😂", "😭", "❤️", "..", "!", "...", "💀", "🙏"]

    def sentence(side):
        s = rng.choice(said[side][: 45 if side else 60] if rng.random() < 0.5 else said[side])
        return s.lower() if rng.random() < 0.5 else s

    out = []
    while len(out) < count:
        side = rng.randint(0, 1)
        by = PHRASES["chat"][
            rng.choice(["ar", "ar", "ar", "ar", "he", "he", "fa", "ur"] if side else ["en", "en", "en", "xx"])
        ]
        other = PHRASES["chat"][
            rng.choice(["en", "en", "en", "xx"] if side else ["ar", "ar", "ar", "he", "fa", "ur"])
        ]
        between = rng.choice([" ", " ", " ", ", "])
        k = rng.random()
        if k < 0.4:
            before = rng.choice(by["before"])
            if "stems" in by and rng.random() < 0.4:
                before = f"{rng.choice(by['helpers'])} {rng.choice(by['beginnings'])}{rng.choice(by['stems'])}"
            kind, t = "thing", f"{before} {rng.choice(things[1 - side])}"
            t += " " + rng.choice(by["after"]) if rng.random() < 0.5 else ""
        elif k < 0.6:
            kind, t = "said", rng.choice(by["says"]) + rng.choice([" ", " ", ": "]) + sentence(1 - side)
        elif k < 0.8:
            kind, t = "aside", rng.choice(other["aside"]) + between + sentence(side)
        else:
            kind, t = "aside", sentence(side) + between + rng.choice(other["aside"])
        e = rng.choice(marks)
        t = space(t + (e.replace("?", "؟") if side else e))
        if RTL.search(t) and re.search("[A-Za-z]", t):
            out.append((f"ch-{kind}", side, t))
    return list(dict.fromkeys(out))


def structures(count):
    """Lines a program or a list wrote around something of the other language: code, labels,
    what a bot announces. The part around it decides."""
    rng = random.Random(71)
    of = passages(rng)
    short = {side: [s for s in v if len(s.split()) <= 5 and not re.search(r"[=<>{}\"'`;:]", s)] for side, v in of.items()}
    word = {side: [s for s in v if len(s.split()) <= 2] for side, v in short.items()}
    lines = PHRASES["structures"]
    out = []
    while len(out) < count:
        kind = rng.choice(list(lines))
        side = rng.randint(0, 1)
        some = lines[kind]["rtl" if side else "ltr"]
        if not some:
            continue
        other = rng.choice((word if kind == "labels" and rng.random() < 0.6 else short)[1 - side])
        t = rng.choice(some).replace("%", other)
        if "#" in t:
            t = re.sub("#", lambda _: str(rng.randint(1, 59)).zfill(2), t)
        out.append((f"st-{kind}", side, space(t)))
    return list(dict.fromkeys(out))


def combine(count):
    """New messages out of passages of both directions. Nobody says which way they read: the
    teacher does."""
    rng = random.Random(51)
    of = passages(rng)
    said = {0: [], 1: []}
    urdu = open(f"{T}/en-ur.tsv", encoding="utf8").read().split("\n")[1:120000:9]
    for c in pairs(1, 120000, 4) + [line.split("\t") for line in urdu]:
        for a, b in ((c[0], c[2]), (c[1], c[3])) if len(c) >= 4 else ():
            if 2 <= len(a.split()) <= 22 and re.search("[A-Za-z]", a) and not RTL.search(a):
                said[0].append(a.rstrip(" .").replace(" '", "'").replace(" ,", ","))
            if 2 <= len(b.split()) <= 22 and RTL.search(b):
                said[1].append(b.rstrip(" ."))
    for name in ("he-IL", "fa-IR", "ur-PK", "ar-SA", "en-US", "fr-FR", "de-DE", "tr-TR", "es-ES", "id-ID"):
        asked = map(json.loads, open(f"{T}/real/massive/1.1/data/{name}.jsonl", encoding="utf8"))
        side = said[int(name[:2] in ("he", "fa", "ur", "ar"))]
        side.extend([d["utt"] for d in asked if d["partition"] == "train"][:2500])
    whole = [t for _, t in pool() if len(t.split()) <= 45]

    def pick(side, most=99):
        words = rng.choice(of[side] if rng.random() < 0.45 else said[side]).split()
        if len(words) > most:
            i = rng.choice([0, 0, rng.randint(0, len(words) - most)])
            words = words[i : i + most]
        return " ".join(words)

    def size():
        return rng.choice([1, 1, 2, 2, 3, 3, 4, 5, 6, 8, 10, 14])

    out = []
    while len(out) < count:
        k, d = rng.random(), rng.randint(0, 1)
        between = rng.choice([" "] * 7 + [", ", ". ", "! ", "? ", " - ", ": ", "... ", "، " if d else ", "])
        if k < 0.35:
            t = pick(d, size()) + between + pick(1 - d, size())
        elif k < 0.62:
            host = pick(d, rng.choice([3, 4, 5, 6, 8, 10, 12])).split()
            i = rng.randint(1, max(1, len(host) - 1))
            t = " ".join(host[:i] + [pick(1 - d, rng.choice([1, 1, 1, 2, 2, 3, 4]))] + host[i:])
        elif k < 0.74:
            host = pick(d, 12).split()
            for _ in range(rng.choice([1, 2, 3])):
                new = pick(1 - d, rng.choice([1, 1, 2]))
                host[rng.randrange(len(host))] = new
            t = " ".join(host)
        elif k < 0.8:
            t = pick(d, size()) + between + pick(1 - d, size())
            t += rng.choice([" ", " ", ". ", "? ", ", "]) + pick(d, rng.choice([1, 2, 2, 3, 4]))
        else:
            words = rng.choice(whole).split()
            n = rng.randint(2, len(words))
            i = rng.choice([0, len(words) - n])
            words = words[i : i + n]
            if rng.random() < 0.4:
                words = [w for w in words if rng.random() > 0.12]
            t = " ".join(words)
        if rng.random() < 0.2:
            t += rng.choice(["؟" if d else "?", "!", "..", "😂", "❤️", "🙏", "."])
        if rng.random() < 0.15:
            t = t.lower()
        p = re.sub(r"#\S+", " ", t)
        if RTL.search(p) and re.search("[A-Za-z]", p) and len(t.split()) <= 34 and len(t) <= 260:
            out.append(space(t))
    return list(dict.fromkeys(out))


def mentions(count):
    """A sentence about a word of the other language: what it means, how it is said, who is called
    so. Whatever that word is, a verb too, the sentence around it decides."""
    rng = random.Random(83)
    of = passages(rng)
    words = {side: [w for w in v if 1 < len(w) and not re.search(r"[\d=<>{}\\\"'`;:|]", w)] for side, v in of.items()}

    def some(side, most):
        w = rng.choice(words[side]).split()
        at, n = rng.randrange(len(w)), rng.randint(1, most)
        return " ".join(w[at : at + n]).strip(".,!?،؟؛…-–()[]«»“”* ")

    out = []
    while len(out) < count:
        side = rng.randint(0, 1)
        t = rng.choice(PHRASES["mentions"]["rtl" if side else "ltr"])
        while "%" in t:
            w = some(1 - side, rng.choice((1, 1, 1, 2, 3)))
            q = rng.random()
            t = t.replace("%", f'"{w}"' if q < 0.15 else f"({w})" if q < 0.2 else w, 1)
        t = t.replace("~", some(side, 4), 1)
        if RTL.search(t) and re.search(r"[A-Za-zÀ-ž]", t):
            out.append(("mn", side, space(t)))
    return list(dict.fromkeys(out))


def by_hand():
    """The messages of `labels.tsv` that are learnt from."""
    texts = {}
    for source in SOURCES:
        for t in messages(source):
            texts.setdefault(key(t), MARKS.sub("", t).strip())
    wanted = [(label, k) for use, _, _, label, k in labels() if use == "learnt" and label != "?"]
    out = [("judged", label == "R", texts[k]) for label, k in wanted if k in texts]
    if len(out) < len(wanted):
        print(len(wanted) - len(out), "judged messages are not in TEXTS/chats")
    return out


def even(rng, rows, count):
    """`count` rows, as many of each kind and direction."""
    by, out, i = collections.defaultdict(list), [], 0
    for r in rows:
        by[r[0], r[1]].append(r)
    for v in by.values():
        rng.shuffle(v)
    while len(out) < min(count, len(rows)):
        out += [v[i] for v in by.values() if i < len(v)]
        i += 1
    return out[:count]


if WHAT == "lessons":
    made = {
        "frames": frames(60000),
        "closers": closers(40000),
        "greetings": greetings(9000) + begun(6000),
        "chatter": chatter(20000),
        "structures": structures(9000),
        "mentions": mentions(9000),
    }
    for name, rows in made.items():
        write(f"{T}/{name}.tsv", rows)
    hand = by_hand()
    write(f"{T}/judged.tsv", hand)
    # The first lesson: messages whose language is known because of how they were made.
    rng = random.Random(3)
    first = even(rng, read(f"{T}/mix.tsv"), 15200) + even(rng, read(f"{T}/own.tsv"), 6800)
    first += even(rng, read(f"{T}/real/train.tsv"), 4800) + even(rng, made["frames"], 13200)
    rng.shuffle(first)
    write(f"{T}/lesson1.tsv", first)
    # The second: the judgements of a person, many times, among messages of the first kind.
    rng = random.Random(5)
    second = hand * 10 + even(rng, made["closers"], 4500) + even(rng, made["frames"], 3500)
    second += even(rng, made["chatter"], 4500) + even(rng, made["structures"], 2500)
    second += even(rng, made["mentions"], 3000)
    second += even(rng, read(f"{T}/mix.tsv"), 3000) + even(rng, read(f"{T}/own.tsv"), 1500)
    second += even(rng, read(f"{T}/real/train.tsv"), 1200)
    rng.shuffle(second)
    write(f"{T}/lesson2.tsv", second)
    rng = random.Random(9)
    ask = [(source, 0, t) for source, t in pool()]
    ask += [("frames", y, t) for _, y, t in rng.sample(made["frames"], 16000)]
    ask += [("closers", y, t) for _, y, t in rng.sample(made["closers"], 9000)]
    write(f"{T}/ask.tsv", ask)
elif WHAT == "combine":
    write(f"{T}/ask.combined.tsv", [("combined", 0, t) for t in combine(int(sys.argv[3]))])
elif WHAT == "join":
    import numpy as np

    def judged(name):
        """What the teachers say, on average: `name.<teacher>.npy` of each."""
        said = [np.load(f"{T}/{name}.{teacher}.npy") for teacher in TEACHERS]
        return np.mean(said, axis=0)

    ask, odds = read(f"{T}/ask.tsv"), judged("ask")
    # What a made-up message was made as counts as much as what the teacher says of it.
    odds = [(q + y) / 2 if kind in ("frames", "closers") else q for (kind, y, _), q in zip(ask, odds, strict=True)]
    # Real messages it is sure of, for the evidence beside the reader; every tenth line is kept from
    # both (`train.py` leaves out the same) to score them with.
    sure = [
        (i, (k, q > 0.5, t))
        for i, ((k, _, t), q) in enumerate(zip(ask, odds))
        if k in SOURCES and abs(q - 0.5) > 0.4
    ]
    write(f"{T}/held.tsv", [r for i, r in sure if i % 10 == 0])
    write(f"{T}/talk.tsv", [r for i, r in sure if i % 10])
    for name in ("judged", "greetings", "structures", "mentions"):
        more = read(f"{T}/{name}.tsv")
        ask += [(name, y, t) for _, y, t in more]
        odds += [y for _, y, _ in more]
    ask += read(f"{T}/ask.combined.tsv")
    odds += list(judged("ask.combined"))
    write(f"{T}/chats.tsv", [(k, q > 0.5, t) for (k, _, t), q in zip(ask, odds, strict=True)])
    np.save(f"{T}/chats.odds.npy", np.array(odds, np.float32))
