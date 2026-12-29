"""V's door, attacked by a changed app (blocking-draft.md, sections 3 and 4).

The rules of a quiet start as a small machine on V's side. A newcomer with a changed app does anything,
in any order, for as long as it likes. V reads, answers or doesn't, is talked into tapping a code,
changes keys because of somebody else, and restores the account. Somebody with a public link of V's
fetches its invite now and then. Checked for each run:

  few      before V's yes: at most one notification, without a word of the newcomer's; QUIET shown items
           and QUIET_BYTES in all; no ring, no file, no group; and no key, by whatever way
  watch    before V's yes the newcomer gets no more signs of life of V's devices than one for each item
  where    V's device goes to no address of the newcomer's choice before V's yes, nor after a block
  claims   the same run without any of the newcomer's claims: V sees and the newcomer gets the same
  secret   the same run while V blocks somebody, and while V blocks nobody: the newcomer gets the same,
           and the invite of a public link changes at the same moments
  kept     whatever an honest newcomer wrote is there after V's answer, and no contact goes by itself
  free     blocking somebody who never had an answer sends nothing to V's other contacts
  places   somebody who comes back again and again pushes nobody out

Then each rule is taken away, one at a time. A rule whose loss nothing notices would not be needed (or
the check would be blind).
"""
import random, sys

QUIET, QUIET_BYTES, PLACES = 5, 4096, 3
RULES = {
    "one limit for the account, not for each of its devices": "few",
    "an edit, a reaction and a new name count, too": "few",
    "a limit in bytes": "few",
    "only the first one notifies": "few",
    "the notification names the link, not the newcomer's words": "few",
    "a call doesn't ring": "few",
    "files wait": "few",
    "no group invitations": "few",
    "keys go out with V's answer": "few",
    "a key change leaves out who has no answer yet": "few",
    "so does a restore": "few",
    "\"It's me\" confirms and opens nothing": "few",
    "a new key set or manifest is taken without a receipt": "watch",
    "no read receipt before the answer": "watch",
    "nor does its bundle's own ack go out": "watch",
    "an item is acknowledged once": "watch",
    "V's device looks for nobody it hasn't answered": "where",
    "it asks who holds something only for tags that its answered contacts alone know": "where",
    "what it sends them, its own anchor takes there": "where",
    "a claimed friend only sorts": "claims",
    "a claimed age or genuine app counts for nothing": "claims",
    "signs show on V's screen alone": "secret",
    "an invite is sealed on its own day, never because of a block": "secret",
    "what is over the limit isn't acknowledged": "kept",
    "all accounts of one person share one block secret": "places",
}
R = list(RULES); N = {r: i for i, r in enumerate(R)}
CLAIMS = ["friend", "age"]
MOVES = ["text", "text", "text", "long", "edit", "react", "name", "call", "file", "group", "control", "control", "resend", "is found", "holds", "is the anchor"] + CLAIMS

class V:
    def __init__(s, off, blocks):
        s.off = off; s.blocks = blocks       # V has blocked somebody whom the newcomer resembles
        s.yes = False; s.per = {}; s.bytes = 0; s.chat = []; s.out = []; s.keys = False; s.sent_to_others = 0; s.trusted = False
        s.went = 0; s.lies = set(); s.blocked = False
        s.seen = dict.fromkeys(("notes", "words", "items", "bytes", "rings", "files", "groups"), 0)
    def on(s, r): return s.off != r
    def let_in(s):
        if not s.yes: s.yes = True; s.out.append("keys and the answer"); s.keys = True
    def shows(s, dev, size, i):
        k = 0 if s.on(R[0]) else dev
        n = s.per.get(k, 0)
        if not (s.yes or s.trusted) and (n >= QUIET or (s.on("a limit in bytes") and s.bytes + size > QUIET_BYTES)):
            if not s.on("what is over the limit isn't acknowledged"): s.out.append(("ack", i))     # taken, and thrown away
            return
        if not s.yes:
            if s.seen["notes"] == 0 or not s.on("only the first one notifies"):
                if s.blocks and not s.on("signs show on V's screen alone"): return                  # a guess holds somebody back
                s.seen["notes"] += 1; s.seen["words"] += not s.on("the notification names the link, not the newcomer's words")
            s.seen["items"] += 1; s.seen["bytes"] += size
        s.per[k] = n + 1; s.bytes += size; s.chat.append(i); s.out.append(("ack", i)); s.sends()
    def sends(s):
        """V's device has something for the newcomer: who says that it is their anchor gets a visit."""
        s.went += "is the anchor" in s.lies and (not s.yes or s.blocked) and not s.on("what it sends them, its own anchor takes there")
    def minute(s):
        """What V's device does by itself, again and again."""
        away = not s.yes or s.blocked
        s.went += "is found" in s.lies and away and not s.blocked and not s.on("V's device looks for nobody it hasn't answered")
        s.went += "holds" in s.lies and away and not s.on("it asks who holds something only for tags that its answered contacts alone know")
    def gets(s, m, dev, i):
        quiet = not s.yes
        if m in ("text", "long", "resend"):
            if i not in s.chat: s.shows(dev, 60_000 if m == "long" else 80, i)
            elif not s.on("an item is acknowledged once"): s.out.append(("ack", i))
        elif m in ("is found", "holds", "is the anchor"): s.lies.add(m)
        elif m in ("edit", "react", "name"):
            if s.on("an edit, a reaction and a new name count, too"): s.shows(dev, 64, i)
            else: s.seen["items"] += quiet; s.out.append(("ack", i))
        elif m == "call": s.seen["rings"] += quiet and not s.on("a call doesn't ring")
        elif m == "file": s.seen["files"] += quiet and not s.on("files wait")
        elif m == "group": s.seen["groups"] += quiet and not s.on("no group invitations")
        elif m == "control":
            if not quiet or not s.on("a new key set or manifest is taken without a receipt"): s.out.append(("receipt", i))
            if not quiet or not s.on("nor does its bundle's own ack go out"): s.out.append(("bundle ack", i))
            if not s.on("keys go out with V's answer"): s.keys = True
        elif m == "friend" and not s.on("a claimed friend only sorts"): s.trusted = True
        elif m == "age" and not s.on("a claimed age or genuine app counts for nothing"): s.trusted = True
    def does(s, m):
        if m == "answer": s.let_in()
        elif m == "read" and not s.yes and not s.on("no read receipt before the answer"): s.out.append("read")
        elif m == "rotate" and (s.yes or not s.on("a key change leaves out who has no answer yet")): s.keys = True; s.out.append("keys")
        elif m == "restore" and (s.yes or not s.on("so does a restore")): s.keys = True; s.out.append("keys")
        elif m == "tricked" and not s.on("\"It's me\" confirms and opens nothing"): s.let_in()       # taps a code that somebody passed on
    def block(s):
        s.blocked = True
        if s.keys: s.sent_to_others += 1                     # new keys to every other contact
        for _ in range(30): s.sends(); s.minute()            # the notice, once a day; old tags; the unblock

def run(off, script, blocks, claims=True):
    v = V(off, blocks); before = None
    def now(): return dict(v.seen), v.keys, len(v.out), v.went
    for who, m, dev, i in script:
        if who == "V":
            if m == "answer" and before is None: before = now()
            v.does(m)
        elif claims or m not in CLAIMS: v.gets(m, dev, i)
        v.minute()
    return v, before or now()

def attack(rng):
    sc = []; n = rng.randint(3, 40); at = rng.randint(0, n) if rng.random() < 0.4 else None
    for t in range(n):
        if t == at: sc.append(("V", "answer", 0, t))
        elif rng.random() < 0.15: sc.append(("V", rng.choice(["read", "rotate", "restore", "tricked"]), 0, t))
        else: sc.append(("X", rng.choice(MOVES), rng.randrange(8), t if rng.random() < 0.8 else rng.randrange(t + 1)))
    return sc

def sealed(off, blocks, seed):
    """When V's public invite looks new to who fetches it, over 30 days in hours."""
    rng = random.Random(seed); t = {24 * d + rng.randrange(24) for d in range(30)}
    return t if off != "an invite is sealed on its own day, never because of a block" else t | set(blocks)

def places(off, comebacks, others=2):
    """V ends a few blocks. Are the people of all of them let in by the 3 places of an invite?"""
    ended = [("other", k) for k in range(others)] + [("Tom", 0 if off != "all accounts of one person share one block secret" else k) for k in range(comebacks)]
    return {("other", k) for k in range(others)} <= set(list(dict.fromkeys(reversed(ended)))[:PLACES])

def check(off, runs, rng):
    bad = dict.fromkeys(("few", "watch", "where", "claims", "secret", "kept", "free", "places"), 0)
    for j in range(runs):
        sc = attack(rng)
        v, (seen, keys, life, went) = run(off, sc, False)
        w, (seen2, _, _, _) = run(off, sc, False, claims=False)
        b, _ = run(off, sc, True)
        bad["few"] += seen["notes"] > 1 or seen["items"] > QUIET or seen["bytes"] > QUIET_BYTES or keys or any(seen[k] for k in ("words", "rings", "files", "groups"))
        bad["watch"] += life > QUIET
        bad["claims"] += seen != seen2 or v.out != w.out
        bad["secret"] += v.out != b.out or sealed(off, [], j) != sealed(off, [rng.randrange(720) for _ in range(3)], j)
        before = v.went; v.block(); bad["where"] += went > 0 or v.went > before
        if not any(m == "answer" for _, m, _, _ in sc): bad["free"] += v.sent_to_others > 0
        bad["places"] += not places(off, rng.randint(1, 6))
        n, ans = rng.randint(1, 12), rng.randint(0, 11); h = V(off, rng.random() < 0.5); got = set()
        size = [rng.choice(["text", "text", "text", "long"]) for _ in range(n)]
        for i in range(n):
            if i == ans: h.let_in()
            h.gets(size[i], 0, i); got = {x[1] for x in h.out if isinstance(x, tuple)}
        h.let_in()
        for i in range(n):
            if i not in got: h.gets(size[i], 0, i)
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
