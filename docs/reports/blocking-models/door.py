"""V's door, attacked by a changed app (blocking-draft.md, sections 3 and 4).

The rules of a quiet start as a small machine on V's side. A newcomer with a changed app does anything,
in any order, for as long as it likes; V reads, answers, or doesn't. Checked for each run:

  few      before V's yes: at most one notification, QUIET shown items, no ring, no file, no group,
           no key, and nothing in the notification that the newcomer wrote
  claims   the same run without any of the newcomer's claims: V sees and the newcomer gets the same
  secret   the same run while V blocks somebody and while V blocks nobody: the newcomer gets the same
  kept     whatever an honest newcomer wrote is there after V's answer, and no contact goes by itself
  free     blocking somebody who never had an answer sends nothing to V's other contacts

Then each rule is taken away, one at a time. A rule whose loss nothing notices would not be needed (or
the check would be blind).
"""
import random, sys

QUIET = 5
RULES = {
    "one limit for the account, not for each of its devices": "few",
    "an edit, a reaction and a new name count, too": "few",
    "only the first one notifies": "few",
    "the notification names the link, not the newcomer's words": "few",
    "a call doesn't ring": "few",
    "files wait": "few",
    "no group invitations": "few",
    "keys go out with V's answer": "few",
    "a claimed friend only sorts": "claims",
    "an echo counts by its secret and after the proof": "claims",
    "a claimed age or genuine app counts for nothing": "claims",
    "signs show on V's screen alone": "secret",
    "no read receipt before the answer": "secret",
    "what is over the limit isn't acknowledged": "kept",
}
R = list(RULES)
CLAIMS = ["friend", "echo", "age"]
MOVES = ["text", "text", "text", "edit", "react", "name", "call", "file", "group", "device", "resend"] + CLAIMS

class V:
    def __init__(s, off, blocks):
        s.on = lambda i: R[i] != off
        s.blocks = blocks                    # V has blocked somebody whom the newcomer resembles
        s.yes = False; s.per = {}; s.seen = {"notes": 0, "words": 0, "items": 0, "rings": 0, "files": 0, "groups": 0}
        s.chat = []; s.out = []; s.keys = False; s.sent_to_others = 0; s.trusted = False
    def let_in(s):
        if not s.yes: s.yes = True; s.out.append("keys and the answer"); s.keys = True
    def shows(s, dev, what, i):
        k = 0 if s.on(0) else dev
        n = s.per.get(k, 0)
        if not s.yes and not s.trusted and n >= QUIET:
            if not s.on(13): s.out.append(("ack", i))     # taken, and thrown away
            return False
        s.per[k] = n + 1
        if not s.yes: s.seen["items"] += 1
        s.chat.append(i); s.out.append(("ack", i))
        if not s.yes and (s.seen["notes"] == 0 or not s.on(2)):
            held = s.blocks and not s.on(11)              # a guess that would hold somebody back
            if held: s.out.pop(); s.chat.pop(); s.per[k] = n; return False
            s.seen["notes"] += 1; s.seen["words"] += not s.on(3)
        return True
    def gets(s, m, dev, i):
        if m in ("text", "resend"):
            if i not in s.chat: s.shows(dev, m, i)
            else: s.out.append(("ack", i))
        elif m in ("edit", "react", "name"):
            if s.on(1): s.shows(dev, m, i)
            else: s.seen["items"] += not s.yes; s.out.append(("ack", i))
        elif m == "call": s.seen["rings"] += (not s.yes and not s.on(4))
        elif m == "file": s.seen["files"] += (not s.yes and not s.on(5))
        elif m == "group": s.seen["groups"] += (not s.yes and not s.on(6))
        elif m == "device" and not s.on(7) and not s.keys: s.keys = True; s.out.append("keys")
        elif m == "friend" and not s.on(8): s.trusted = True
        elif m == "echo" and not s.on(9): s.trusted = True   # its secret can't be guessed: 128 bits
        elif m == "age" and not s.on(10): s.trusted = True
    def reads(s):
        if not s.yes and not s.on(12): s.out.append("read")
    def block(s):
        if s.keys: s.sent_to_others += 1                     # new keys to every other contact

def run(off, script, blocks, claims=True):
    v = V(off, blocks); before = None
    for who, m, dev, i in script:
        if who == "V":
            if m == "answer":
                if before is None: before = (dict(v.seen), v.keys)
                v.let_in()
            elif m == "read": v.reads()
        elif claims or m not in CLAIMS: v.gets(m, dev, i)
    if before is None: before = (dict(v.seen), v.keys)
    return v, before

def attack(rng):
    sc = []; n = rng.randint(3, 40); at = rng.randint(0, n) if rng.random() < 0.4 else None
    for t in range(n):
        if t == at: sc.append(("V", "answer", 0, t))
        elif rng.random() < 0.1: sc.append(("V", "read", 0, t))
        else: sc.append(("X", rng.choice(MOVES), rng.randrange(8), t))
    return sc

def honest(rng):
    """Writes some texts, sends again what has no acknowledgement, and V answers one day."""
    return rng.randint(1, 12), rng.randint(0, 11)

def check(off, runs, rng):
    bad = {"few": 0, "claims": 0, "secret": 0, "kept": 0, "free": 0}
    for _ in range(runs):
        sc = attack(rng)
        v, (seen, keys) = run(off, sc, False)
        w, (seen2, _) = run(off, sc, False, claims=False)
        b, _ = run(off, sc, True)
        bad["few"] += seen["notes"] > 1 or seen["items"] > QUIET or keys or any(seen[k] for k in ("words", "rings", "files", "groups"))
        bad["claims"] += (seen != seen2 or v.out != w.out)
        # a read receipt tells when V is there, whoever V blocks: it counts here as well
        bad["secret"] += (v.out != b.out) or ("read" in v.out)
        if not any(m == "answer" for _, m, _, _ in sc): v.block(); bad["free"] += v.sent_to_others > 0
        n, ans = honest(rng); h = V(off, rng.random() < 0.5); got = set()
        for i in range(n):
            if i == ans: h.let_in()
            h.gets("text", 0, i); got = {x[1] for x in h.out if isinstance(x, tuple)}
        h.let_in()
        for i in range(n):
            if i not in got: h.gets("text", 0, i)
        bad["kept"] += set(h.chat) != set(range(n))
    return bad

if __name__ == "__main__":
    runs = int(sys.argv[1]) if len(sys.argv) > 1 else 200_000
    b = check(None, runs, random.Random(1))
    print(f"all rules, {runs} attacks:", b); assert not any(b.values())
    blind = []
    for r in R:
        b = check(r, runs // 40, random.Random(2)); hit = [k for k, x in b.items() if x]
        print(f"without '{r}': " + ", ".join(f"{k} broken in {100 * b[k] / (runs // 40):.0f} %" for k in hit))
        if RULES[r] not in hit: blind.append(r)
    assert not blind, blind
