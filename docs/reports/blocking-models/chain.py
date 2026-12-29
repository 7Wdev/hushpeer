"""A chain of people: attacked (blocking-draft.md, 3.3).

V gives each friend C a key; C gives each friend X a key made from it. Whoever X has had as a friend
for KNOWN days gets a word from X for every door that X has a key to. So N, who joins V, can show
that somebody known to a friend of V's knows N, and nobody on the way learns whose door it is.
V burns the person whose word a comeback came on.

  C1  Once V's link lets in only known people, comebacks <= people at two steps who took one of Tom's
      accounts in, or help him with a changed app (one each) + BURN x friends of V's who did.
  C2  Nobody innocent whom somebody knows is stopped, but where all their chains hang on burnt people.
  C3  A word is of no use for another account, another door or another month, and can't be changed.
  C4  Lists have one size. Two lists with the same doors in them have nothing in common.
Then each rule is taken out by itself, and a promise has to break.
"""
import hashlib, os, random, sys
RULES = ("the word names the account", "the mark can't be changed", "one mark for a person, whoever passes the key on", "Tom's own account is burnt at the block", "a word burns with a comeback", "a friend burns after BURN", "only friends of KNOWN days count")
H = lambda k, *p: hashlib.blake2b(b"".join(len(x).to_bytes(2, "big") + x for x in p), key=k, digest_size=32).digest()
X = lambda a, b: bytes(x ^ y for x, y in zip(a, b))
KEYS, WORDS, TABLES, BURN = 128, 256, 16, 3                             # keys C gives X; words X gives N; tables N shows
W = 21                                                                  # a word: 7 B to find it, 8 B masked mark, 6 B seal
b = lambda i: i.to_bytes(8, "big")
class Door:
    """V's side: everything comes from two secrets"""
    def __init__(s, v): s.root, s.group, s.v = H(b"root", b(v), SALT), H(b"group", b(v), SALT), v
    def key(s, c): return H(s.root, b(c))                               # to a friend, once
    def mark(s, x): return H(s.group, b(x))[:8]                         # the group key goes to every friend
def pass_on(k1, group, slot, x, on):
    """C to X: a key, and X's mark under a mask that X can't take off"""
    m = H(group, b(x))[:8] if on(RULES[2]) else H(k1, b"slot", b(slot))[:8]
    return H(k1, b"next", b(slot)), X(m, H(k1, b"mask", b(slot))), H(k1, b"seal", b(slot), m)[:6]
def word(k2, masked, seal, n, month, on): return H(k2, b"find", b(n) if on(RULES[0]) else b"", b(month))[:7] + masked + seal
def read(door, friends, shown, n, month, on):
    """V tries each friend and slot; returns [(friend, mark)]"""
    have = {shown[i:i + 7]: shown[i + 7:i + W] for i in range(0, len(shown), W)}; out = []
    for c in friends:
        k1 = door.key(c)
        for slot in range(KEYS + 1):
            r = have.get(H(H(k1, b"next", b(slot)), b"find", b(n) if on(RULES[0]) else b"", b(month))[:7])
            if r is None: continue
            m = X(r[:8], H(k1, b"mask", b(slot)))
            if on(RULES[1]) and H(k1, b"seal", b(slot), m)[:6] != r[8:]: continue
            out.append((c, m))
    return out
SALT = b"s"
def crypto():
    """with real bytes"""
    global SALT; SALT = os.urandom(16); on = lambda r: True; v, c, c2, x, n = 1, 2, 3, 4, 5; d = Door(v)
    a, a2 = pass_on(d.key(c), d.group, 7, x, on), pass_on(d.key(c2), d.group, 9, x, on)
    w = word(*a, n, 1, on); fr = [c, c2]; got = read(d, fr, w, n, 1, on); assert got == [(c, d.mark(x))]
    assert read(d, fr, word(*a2, n, 1, on), n, 1, on) == [(c2, d.mark(x))], "one person, one mark"
    assert not read(d, fr, w, 6, 1, on) and not read(d, fr, w, n, 2, on) and not read(Door(9), fr, w, n, 1, on), "C3"
    for i in range(W):
        assert not read(d, fr, w[:i] + bytes([w[i] ^ 1]) + w[i + 1:], n, 1, on), "C3: changed"
    doors = [Door(i) for i in range(100, 200)]                          # the same 100 doors, passed on by two friends
    lists = [[p for q in (pass_on(D.key(f), D.group, s, x, on) for s, D in enumerate(doors)) for p in q] for f in (c, c2)]
    assert not set(lists[0]) & set(lists[1]), "C4"
    real = b"".join(b"".join(pass_on(D.key(c), D.group, s, x, on)) for s, D in enumerate(doors)); bits = int.from_bytes(real, "big").bit_count() / (8 * len(real))
    print(f"real bytes: C3 and C4 hold; bits set {bits:.3f}; C gives X {KEYS * 46} B, X gives N {WORDS * W} B a month, N shows V {TABLES * WORDS * W} B once")
def graph(rng, n, deg):
    """circles of about 25, with friends across: most friends share friends"""
    g = {i: set() for i in range(n)}; home = [rng.randrange(max(1, n // 25)) for _ in range(n)]; at = {}
    for i, h in enumerate(home): at.setdefault(h, []).append(i)
    for i in range(n):
        for _ in range(max(1, round(rng.expovariate(2 / deg)))):
            j = rng.choice(at[home[i]]) if rng.random() < .75 else rng.randrange(n)
            if i != j: g[i].add(j); g[j].add(i)
    return g
def known(rng, g, v, n):
    """is there a chain to v among what fits: N's drawn friends, the doors that X's list has room for"""
    fr = list(g[n]); fr = rng.sample(fr, TABLES) if len(fr) > TABLES else fr
    for x in fr:
        if v in g[x]: return True
        via = [c for c in g[x] if v in g[c]]
        total = sum(min(KEYS, len(g[c])) for c in g[x]); room = WORDS - min(64, len(g[x]))
        if any(rng.random() < min(1, room / max(1, total)) for _ in via): return True
    return False
def play(rng, off=None):
    """V has friends; some are taken in by Tom's accounts, or help him. He shows as little as he can each time"""
    on = lambda r: r != off
    global SALT; SALT = rng.randbytes(8); ids = iter(range(10_000, 10 ** 9)); v, tom = 1, 2; d = Door(v)
    C = list(range(10, 10 + rng.randint(2, 12))); circle = {c: list(range(100 * c, 100 * c + rng.randint(1, 15))) for c in C}
    shared = {c: rng.sample(sum(circle.values(), []), 2) for c in C}    # people who know several friends of V's
    slots = {c: circle[c] + [x for x in shared[c] if x not in circle[c]] + ([tom] if rng.random() < .5 else []) for c in C}
    people = sorted({x for s in slots.values() for x in s} - {tom})
    took = set(rng.sample(people, min(len(people), rng.randint(0, 4)))); helps = set(rng.sample(people, min(len(people), rng.randint(0, 2))))
    ctook = set(rng.sample(C, rng.randint(0, 1))); chelps = set(rng.sample(C, rng.randint(0, 1))); new_friend = 99
    keys = {(c, x): pass_on(d.key(c), d.group, s, x, on) for c in C for s, x in enumerate(slots[c])}
    own = {c: pass_on(d.key(c), d.group, KEYS, c, on) for c in C}       # C's own word, for whom C knows
    burnt, tally, back = {d.mark(tom)} if on(RULES[3]) else set(), {}, 0
    allowed = len(took | helps) + BURN * len(ctook | chelps); seen = []
    def door(n, shown, roots):
        got = [(c, m) for c, m in read(d, roots, shown, n, 1, on) if m not in burnt and (tally.get(c, 0) < BURN or not on(RULES[5]))]
        return got
    def innocent():
        x = rng.choice(people); n = next(ids); ks = [keys[c, x] for c in C if (c, x) in keys]
        ok = door(n, b"".join(word(*k, n, 1, on) for k in ks), C)
        if not ok: assert d.mark(x) in burnt or all(tally.get(c, 0) >= BURN for c in C if (c, x) in keys), "C2: somebody known was stopped"
    for _ in range(40):
        innocent(); n = next(ids); how = rng.choice(["nobody", "own", "took", "took", "helper", "friend took", "friend helps", "replay", "changed mark", "fresh friend", "collected"]); w = b""
        if how == "own": ks = [k for (c, x), k in keys.items() if x == tom]; w = word(*rng.choice(ks), n, 1, on) if ks else b""
        elif how in ("took", "helper"):                                 # one of the words of one person: the fewest burn
            p = list(took if how == "took" else helps); ks = [k for (c, x), k in keys.items() if p and x == rng.choice(p)]; w = word(*rng.choice(ks), n, 1, on) if ks else b""
        elif how == "friend took" and ctook: w = word(*own[min(ctook)], n, 1, on)
        elif how == "friend helps" and chelps:                          # C's changed app makes up people
            c = min(chelps); w = word(*pass_on(d.key(c), d.group, rng.randrange(KEYS), next(ids), on), n, 1, on)
        elif how == "collected":                                        # an innocent person joined Tom's own link, and showed him words
            x = rng.choice(people); w = word(*rng.choice([keys[c, x] for c in C if (c, x) in keys]), next(ids), 1, on)
        elif how == "replay" and seen: w = rng.choice(seen)
        elif how == "changed mark":
            ks = [k for (c, x), k in keys.items() if x == tom or x in took | helps]
            if ks: k = rng.choice(ks); w = word(k[0], rng.randbytes(8), k[2], n, 1, on)
        elif how == "fresh friend": w = word(*pass_on(d.key(new_friend), d.group, 3, next(ids), on), n, 1, on)   # an account of Tom's that V let in a week ago
        roots = C if on(RULES[6]) else C + [new_friend]
        if w: seen.append(w)
        got = door(n, w, roots)
        if got:
            back += 1; assert back <= allowed, f"C1: {back} comebacks, {allowed} allowed (the last: {how})"
            if on(RULES[4]):
                for c, m in got: burnt.add(m); tally[c] = tally.get(c, 0) + 1
    return back, allowed
if __name__ == "__main__":
    crypto(); N = int(sys.argv[1]) if len(sys.argv) > 1 else 300; rng = random.Random(4); tot = al = 0
    for _ in range(N): x, y = play(rng); tot += x; al += y
    print(f"{N} worlds, 40 tries each: no promise broken; comebacks {tot / N:.2f} a world, allowed {al / N:.2f}")
    for rule in RULES:
        rng = random.Random(4)
        for i in range(N):
            try: play(rng, rule)
            except AssertionError as e: print(f"without '{rule}': world {i}: {e}"); break
        else: print(f"without '{rule}': no promise broken")
    print("who is known, of people who use Hushpeer already and join a stranger's link (friends made up):")
    for n, deg in ((60, 3), (300, 4), (300, 8), (3000, 8), (3000, 20), (20000, 20)):
        rng = random.Random(9); g = graph(rng, n, deg); hit = one = near = nh = tot = 0
        for _ in range(3000):
            v, m = rng.sample(range(n), 2)
            if m in g[v]: continue
            k = known(rng, g, v, m); tot += 1; hit += k; one += any(v in g[x] for x in g[m])
            x = rng.choice(sorted(g[rng.choice(sorted(g[v]))] | {v})); y = rng.choice(sorted(g[x]))      # somebody who got the link by way of people
            if y != v and y not in g[v]: near += 1; nh += known(rng, g, v, y)
        print(f"  {n:6} people, {sum(map(len, g.values())) / n:4.1f} friends each: drawn from everybody {hit / tot:4.0%} (a friend in common {one / tot:4.0%}); link passed on by people {nh / max(1, near):4.0%}")
