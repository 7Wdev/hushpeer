"""What the programs of this directory share: which messages count, and how names and links are
taken out before anything is stored."""

import hashlib
import re

RTL = re.compile("[\u05d0-\u05ea\u0620-\u064a\u066e-\u06d3\u06fa-\u06ff\u0750-\u077f]")
RTL_WORD = re.compile("[\u05d0-\u05ea\u0620-\u065f\u066e-\u06d3\u06fa-\u06ff\u0750-\u077f]{2,}")
LATIN_WORD = re.compile("[A-Za-z\u00c0-\u024f]{2,}")
MARKS = re.compile("[\u200e\u200f\u202a-\u202e\u2066-\u2069]")
NAME = re.compile(r"(?<![\w.])@[\w.]+:?")
LINK = re.compile(r"(?:https?://|www\.|pic\.twitter\.com/|t\.co/)\S+", re.I)
MAIL = re.compile(r"\S+@\S+\.\S+")
NUMBER = re.compile(r"\+?\d[\d \-]{7,}\d")


def clean(t):
    """A message without user names, links, e-mail addresses and phone numbers."""
    t = t.replace("\r", " ").replace("\t", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
    t = re.sub(r"^RT @\w+: ?", "", t)
    for one in (MAIL, NAME, LINK, NUMBER):
        t = one.sub(" ", t)
    return re.sub(r"[ \u00a0]+", " ", t).strip()


def mixed(t):
    """Words of both directions once hashtags are gone; a message, not an article."""
    if not RTL.search(t):
        return False
    p = re.sub(r"#\S+", " ", t)
    return bool(RTL_WORD.search(p) and LATIN_WORD.search(p)) and 3 <= len(t.split()) <= 60 and len(t) <= 400


def key(t):
    """A message's name in `labels.tsv`: its letters and digits, hashed."""
    return hashlib.sha1(re.sub(r"\W+", "", t.lower()).encode()).digest()[:8]


def sealed(t):
    """Half of all messages are only ever scored in totals. The text alone decides which."""
    return key(t)[7] & 1 == 1


def read(path):
    """`kind, 1 for right to left, text` of each line."""
    rows = (line.split("\t", 2) for line in open(path, encoding="utf8").read().split("\n"))
    return [(r[0], int(r[1]), r[2]) for r in rows if len(r) == 3]


def write(path, rows):
    with open(path, "w", encoding="utf8") as f:
        f.write("".join(f"{a}\t{int(b)}\t{c}\n" for a, b, c in rows))
    print(path, len(rows))


def labels():
    """`labels.tsv`: (use, source, weight, label, key) of every message judged by hand."""
    path = __file__.replace("texts.py", "labels.tsv")
    rows = [line.split("\t") for line in open(path, encoding="utf8").read().split("\n") if line and line[0] != "#"]
    return [(use, source, float(weight), label, bytes.fromhex(k)) for use, source, weight, label, k in rows]
