"""A friend's device vouches: tried out with real sizes (docs/spec/M5c-blocking.md, section 3).

C's device gives each contact X a table. X looks up in it the account id of whoever X wants to join.
If that is a contact V of C's, what comes out is C's word for V: "X has been my contact for so long", under
the secret that only C and V share. If not, it is random bytes, and X can't tell which of the two.

The table is an oblivious key-value store over GF(2) (Garimella, Pinkas, Rosulek, Trieu, Yanai,
CRYPTO 2021): row(key) . table = value for each key that is in it, everything else is random.
"""
import hashlib, os, random, time

H = lambda k, *p: hashlib.blake2b(b"".join(len(x).to_bytes(2, "big") + x for x in p), key=k, digest_size=32).digest()
SPARE = 40                                   # columns more than rows: the odds of no solution are 2^-40
SIZES = (256, 1024)                          # a table only says whether C has more than 256 contacts
def row(seed, key, m): return int.from_bytes(hashlib.shake_128(seed + key).digest(m // 8 + 1), "big") & ((1 << m) - 1)
STEPS = (0, 1, 2, 4)                         # contacts for at least so many quarters, when the table was made
def word(k, x, epoch, step, seed):
    """The epoch is a quarter of a year. The seed is the table's own. Without it C's word for V is the
    same in two tables of one quarter and everything else isn't, so X finds out who C's contacts are."""
    e, s = epoch.to_bytes(2, "big"), bytes([step])
    return H(k, b"vouch", x, e, seed, s)[:15] + bytes([step ^ H(k, b"step", x, e, seed)[0]])
def reads(k, x, epoch, seed, w):
    e = epoch.to_bytes(2, "big"); s = bytes([w[15] ^ H(k, b"step", x, e, seed)[0]])
    return s[0] if H(k, b"vouch", x, e, seed, s)[:15] == w[:15] else None
def before(epoch, step, block):
    """Whether the word proves a friendship from before the block (both as quarters; block with its fraction)."""
    return epoch - STEPS[step] <= block

class Tables:
    """C's side, for one contact X. The rows are C's for all tables of a quarter, so the work on the matrix is
    done once for all contacts; the seed in the words is each table's own."""
    def __init__(s, keys):
        n = next(z for z in SIZES if z >= len(keys)); s.m = n + SPARE; s.seed = os.urandom(8)
        ks = list(keys) + [os.urandom(32) for _ in range(n - len(keys))]; s.n = n
        rows = []                             # (row, which right-hand sides are added up in it)
        for i, k in enumerate(ks):
            r, c = row(s.seed, k, s.m), 1 << i
            for pr, pc, p in rows:
                if r >> p & 1: r ^= pr; c ^= pc
            assert r; p = r.bit_length() - 1
            rows = [(a ^ r, b ^ c, q) if a >> p & 1 else (a, b, q) for a, b, q in rows] + [(r, c, p)]
        s.rows = rows
    def table(s, ks, x, epoch, step, own=None):
        own = own or os.urandom(8); values = [word(k, x, epoch, step, own) for k in ks]
        v = [int.from_bytes(x, "big") for x in values] + [int.from_bytes(os.urandom(16), "big") for _ in range(s.n - len(values))]
        t = [int.from_bytes(os.urandom(16), "big") for _ in range(s.m)]; piv = {p for _, _, p in s.rows}
        free = [j for j in range(s.m) if j not in piv]
        for r, c, p in s.rows:
            x = 0
            while c: b = c & -c; x ^= v[b.bit_length() - 1]; c ^= b
            for j in free:
                if r >> j & 1: x ^= t[j]
            t[p] = x
        return s.seed, own, t
def look(tab, key):
    seed, _, t = tab; r = row(seed, key, len(t)); x = 0
    while r: b = r & -r; x ^= t[b.bit_length() - 1]; r ^= b
    return x.to_bytes(16, "big")

def check_size(words, contacts):
    """V's side: every word against every contact, for two quarters."""
    t0 = time.time(); ws = [(os.urandom(8), os.urandom(16)) for _ in range(words)]; ks = [os.urandom(32) for _ in range(contacts)]
    hit = sum(reads(k, b"x" * 32, e, s, w) is not None for s, w in ws for k in ks for e in (1, 2))
    return hit, time.time() - t0

if __name__ == "__main__":
    acc = lambda: os.urandom(32); E = 108
    for n in (20, 120, 256, 500):
        vs = {acc(): os.urandom(32) for _ in range(n)}; x = acc()
        t0 = time.time(); T = Tables(list(vs)); t1 = time.time(); tab = T.table(vs.values(), x, E, 3); t2 = time.time()
        assert all(reads(k, x, E, tab[1], look(tab, v)) == 3 for v, k in vs.items())
        size = 16 + 16 * len(tab[2])
        print(f"{n:4} contacts: table {size:5} B, {size * n / 1e6:6.3f} MB a quarter for all; matrix {1e3 * (t1 - t0):5.0f} ms once, a table {1e3 * (t2 - t1):4.0f} ms (Python)")
    # X sees no difference between who is in it and who isn't
    vs = {acc(): os.urandom(32) for _ in range(50)}; x = acc(); T = Tables(list(vs)); inn, out = [], []; strangers = [acc() for _ in vs]
    for _ in range(200):
        tab = T.table(vs.values(), x, E, 3); inn += [look(tab, v) for v in vs]; out += [look(tab, v) for v in strangers]
    ones = lambda s: sum(int.from_bytes(w, "big").bit_count() for w in s) / (128 * len(s))
    sd = 0.5 / (128 * len(inn)) ** 0.5
    print(f"bits set: who is in it {ones(inn):.4f}, who isn't {ones(out):.4f} (a coin: 0.5000, give or take {sd:.4f})")
    assert all(abs(ones(s) - 0.5) < 5 * sd for s in (inn, out)) and len(set(inn + out)) == len(inn + out)
    a, b = (T.table(vs.values(), x, E, 3, own=bytes(8)) for _ in range(2))
    print(f"control, without the seed in the word: two tables of one quarter give away {sum(look(a, v) == look(b, v) for v in vs)} of {len(vs)} contacts, and {sum(look(a, v) == look(b, v) for v in strangers)} strangers")
    # orch's idea, the seed from a secret of C's account, so that two devices make the same: they do only
    # while both have the same contacts. One has a contact more, and X sees which places stayed
    more = dict(vs); more[acc()] = os.urandom(32); same = H(b"C's secret", x)[:8]
    a, b = T.table(vs.values(), x, E, 3, own=same), Tables(list(more)).table(more.values(), x, E, 3, own=same)
    print(f"the same seed from two devices of C's, one with a contact more: {sum(look(a, v) == look(b, v) for v in vs)} of {len(vs)} contacts given away")
    a, b = (T.table(vs.values(), x, E, 3) for _ in range(2))
    assert not any(look(a, v) == look(b, v) for v in vs)
    # Tom, with a changed app: a contact of Clara's who has a table for his old account
    kCV = os.urandom(32); V = acc(); old, new = acc(), acc(); others = {acc(): os.urandom(32) for _ in range(40)}
    T = Tables([V, *others]); tab = T.table((kCV, *others.values()), old, E, 3); s, w = tab[1], look(tab, V)
    assert reads(kCV, old, E, s, w) == 3
    tries = {"Clara's word for the old account": w, "with another step in it": w[:15] + os.urandom(1), "random": os.urandom(16),
             "made with a key that V gave Tom": word(os.urandom(32), new, E, 3, s), "what the table says of the new account": look(tab, new)}
    for what, t in tries.items(): assert reads(kCV, new, E, s, t) is None, what
    assert reads(kCV, old, E + 2, s, w) is None                  # and it ends two quarters after Clara's last table
    got = sum(reads(kCV, new, E, s, os.urandom(16)) is not None for _ in range(200_000))
    print(f"Tom's new account: {len(tries)} ways to use Clara's word for the old one, none works; of 200 000 random ones {got}")
    # no word calls a friendship older than it is: every start, table and block, in 20ths of a quarter
    wrong = missed = n = 0
    for start in range(200, 400, 3):
        for q in range(start // 20 + 1, 24):
            step = max(i for i, s in enumerate(STEPS) if q * 20 - start >= s * 20)
            for block in range(q * 20 - 60, q * 20 + 40):
                n += 1; ok = before(q, step, block / 20); wrong += ok and start > block; missed += not ok and start <= block
    assert not wrong
    print(f"before the block or not: {n} cases, none called older than it is; {100 * missed / n:.1f} % older ones aren't recognised, and V is asked")
    hit, secs = check_size(256, 120)
    print(f"V checks 256 words against 120 contacts: {256 * 120 * 2} hashes, {hit} false, {secs * 1e3:.0f} ms in Python")
