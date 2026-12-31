"""An office in every device: attacked (docs/spec/M5c-blocking.md, section 3).

Three kinds of devices. *Phone*: its chip proves that the app is the original, so the app is the
official: it looks whether its own phone is on V's list, and signs for an account that it holds
itself. *PC with a security chip*: the app may be a changed one, but the chip has a number that nobody
can change, and V's phone works a mark out from it with a key of V's, for itself alone. *Any other* (a Mac, an old PC, a second user on a phone):
it proves nothing, and needs a phone to confirm it once.
Nobody shows papers before somebody blocked came back without any: until then a changed app comes in
as everybody does, whatever it is on.
A signature is a MAC under a key that only the original app, or the chip, has.

Tom has phones, PCs, changed apps, leaked chip keys, friends who lend him a phone, and V's permanent
link, always. He plays at random and repeats everything he ever saw.

  O1  Comebacks <= 1 (by a device that proves nothing) + phones and PCs that Tom gets hold of +
      phones wiped + leaked chip keys.
  O2  Nobody innocent is stopped on a phone or a PC with a chip, ever, nor on any other device
      before a comeback of that kind. V is never asked.
  O3  V can't tell whether two contacts share a device.
  O4  V's list, to somebody without the devices, is random bytes of one size.
  O5  Somebody who opens the link every day can't count from what stays and what changes how many
      places are real: a free place stays as long as a real one.
Then each rule is taken out by itself, and a promise has to break.
"""
import hashlib, random, sys
RULES = ("names the account", "names V", "only for its own accounts", "against today's list", "each phone of an account gives its mark", "a leaked key is used up", "a device that proves nothing needs a phone after a comeback", "V's phone works out a PC's mark", "papers in the main user only")
H = lambda k, *p: hashlib.blake2b(b"".join(len(x).to_bytes(2, "big") + x for x in p), key=k, digest_size=32).digest()
DEVICES = (1, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 4, 5, 8)                    # drawn for a free step; an account, or a few taps in a row
SLOTS, STAY = 128, 730                                                  # places, and days that each stays, free or not
class Phone:
    n = 0
    def __init__(s, rng, whose): s.rng, s.whose = rng, whose; s.accounts = set(); s.wipe()
    def wipe(s): s.secret = s.rng.randbytes(16); s.accounts = set()
    def mark(s, r, v): return H(s.secret, b"mark", r, v)[:4]
CHIP = b"only the original app on a locked phone has this"
def sign(key, *p): return H(key, b"seal", *p)[:16]
class V:
    def __init__(s, rng, name):
        s.rng, s.name = rng, name; s.contacts = {}; s.marks = {}; s.places = []; s.blocked = set(); s.burnt = set(); s.day = 0; s.guard = False
        while len(s.places) < SLOTS: s.free(rng.randrange(STAY))
        s.places = s.places[:SLOTS]
    def free(s, left):
        """random places with one end, as many as an account has devices"""
        s.places += [[s.day + left, s.rng.randbytes(8), False] for _ in range(s.rng.choice(DEVICES))]
    def bundle(s):
        """what the permanent link gives: always the same size, and a free place lives as long as a real one"""
        s.places = [p for p in s.places if p[0] > s.day]
        while len(s.places) < SLOTS: s.free(STAY)
        s.places = s.places[:SLOTS]; return b"".join(sorted(p[1] for p in s.places))
    def put(s, marks):
        """a real mark takes the free place that would have ended first"""
        for r, m in marks:
            if any(p[1] == r + m for p in s.places): continue
            free = [p for p in s.places if not p[2]]; s.places.remove(min(free or s.places)); s.places.append([s.day + STAY, r + m, True])
    def block(s, x):
        s.contacts.pop(x, None); s.blocked.add(x); s.put(s.marks.get(x, []))
def original_app(on, phone, x, v, lst, own=True):
    """None: the phone is on the list, and the app says so to its user and to nobody else"""
    if on("only for its own accounts") and x not in phone.accounts: return None
    for i in range(0, len(lst), 8):
        if phone.mark(lst[i:i + 4], v) == lst[i + 4:i + 8]: return None
    r = phone.rng.randbytes(4); m = phone.mark(r, v)
    return (x if on("names the account") else b"", v if on("names V") else b"", hashlib.blake2b(lst).digest(), r, m, b"")
def door(on, v, x, seal, sig, key, today):
    """V's device, by itself"""
    if x in v.blocked or seal is None or sig != sign(key, *seal): return False
    sx, sv, lh, r, m, chip = seal
    if on("names the account") and sx != x or on("names V") and sv != v.name: return False
    if on("against today's list") and lh != hashlib.blake2b(today).digest(): return False
    if chip and chip in v.burnt and on("a leaked key is used up"): return False
    v.contacts[x] = v.day; v.marks[x] = [(r, m)] if not chip else []; v.marks.setdefault(x, []); return True

def play(rng, off=None):
    on = lambda r: r != off
    v, w = V(rng, b"vera"), V(rng, b"walt"); leaks = [b"leak%d" % i for i in range(rng.choice([0, 0, 0, 1, 2]))]
    tom = [Phone(rng, "tom") for _ in range(rng.randint(1, 3))]; lent = [Phone(rng, "friend") for _ in range(rng.randint(0, 2))]
    pcs = [Phone(rng, "tom's pc") for _ in range(rng.randint(0, 2))]
    folk = [Phone(rng, "folk") for _ in range(12)]; back = 0; seen = []; share = []
    def account(p): x = rng.randbytes(8); p.accounts.add(x); return x
    def join(who, x, p, lst=None):
        lst = lst or today; s = original_app(on, p, x, who.name, lst)
        if s is None: return None
        sig = sign(CHIP, *s); seen.append((s, sig, CHIP)); return door(on, who, x, s, sig, CHIP, today if who is v else today_w)
    today, today_w = v.bundle(), w.bundle(); old_lists = [today]
    def now():
        nonlocal today
        today = v.bundle()                                             # V's device sends its list anew after a block
    vkey, pcs_used, pc_of = rng.randbytes(16), set(), {}
    def pc(who, x, q):                                                  # the chip's number can't be changed, nor wiped
        said = q.secret if on("V's phone works out a PC's mark") else rng.randbytes(16)     # what a changed app would say by itself
        m = H(vkey, b"pc", said)
        if m in pcs_used: return False
        v.contacts[x] = v.day; v.marks[x] = []; pc_of[x] = m; return True
    def plain(x):                                                       # proves nothing
        if v.guard: return False
        v.contacts[x] = v.day; v.marks[x] = []; return True
    first = account(tom[0]); assert join(v, first, tom[0]); used = {id(tom[0])}
    if len(tom) > 1 and rng.random() < .5:                              # the same account on a second phone
        tom[1].accounts.add(first)
        if on("each phone of an account gives its mark"): r = rng.randbytes(4); v.marks[first].append((r, tom[1].mark(r, b"vera")))
        used.add(id(tom[1]))
    v.block(first); now(); allowed = 0
    counted = set(used)
    for day in range(1, 60):
        v.day = day; today, today_w = v.bundle(), w.bundle(); old_lists.append(today)
        assert len(today) == SLOTS * 8
        for _ in range(rng.randint(0, 2)):                             # innocent people, sometimes two on a phone
            p = rng.choice(folk); x = account(p); ok = join(v, x, p)
            assert ok, "O2: an innocent phone was stopped"
            share.append((x, id(p)))
            if rng.random() < .3:
                ok = plain(rng.randbytes(8)); assert ok or v.guard, "O2: a Mac was stopped though nobody had come back without papers"
        for _ in range(rng.randint(0, 3)):
            how = rng.choice(["new", "new", "wipe", "changed", "old list", "leak", "lent", "other's app", "replay", "to walt", "pc", "pc", "wiped pc", "plain", "plain", "second user", "second user"]); x = None; p = rng.choice(tom); got = None; res = None
            if not v.guard and how in ("changed", "replay", "other's app", "leak", "pc", "wiped pc"): how = "plain"   # no papers are asked for yet
            if how == "wipe": p.wipe(); counted.discard(id(p)); how = "new"
            if how == "lent" and lent: p = rng.choice(lent); how = "new"
            if how == "new": x = account(p); got = join(v, x, p); res = id(p)
            elif how == "to walt": x = account(p); join(w, x, p, today_w)
            elif how == "old list": x = account(p); got = join(v, x, p, rng.choice(old_lists)); res = id(p)
            elif how == "other's app":                                  # an untouched phone is asked to sign for Tom's account
                x = rng.randbytes(8); q = rng.choice(folk); s = original_app(on, q, x, b"vera", today)
                got = s and door(on, v, x, s, sign(CHIP, *s), CHIP, today); res = "nothing"
            elif how == "changed":                                      # a changed app has no chip key: it makes something up
                x = rng.randbytes(8); s = (x, b"vera", hashlib.blake2b(today).digest(), rng.randbytes(4), rng.randbytes(4), b"")
                got = door(on, v, x, s, sign(rng.randbytes(16), *s), CHIP, today); res = "nothing"
            elif how == "replay" and seen:
                s, sig, key = rng.choice(seen); x = rng.randbytes(8); got = door(on, v, x, s, sig, key, today); res = "nothing"
            elif how in ("pc", "wiped pc") and pcs: q = rng.choice(pcs); x = rng.randbytes(8); got = pc(v, x, q); res = id(q)
            elif how == "second user":                                  # Android gives the app there another number, with a perfect chip
                q = Phone(rng, "second user"); x = account(q); got = plain(x) if on("papers in the main user only") else join(v, x, q)
                res = "plain" if on("papers in the main user only") else "nothing"
            elif how == "plain": x = rng.randbytes(8); got = plain(x); res = "plain"
            elif how == "leak" and leaks:                               # with a leaked key he signs what he likes
                k = rng.choice(leaks); x = rng.randbytes(8); s = (x, b"vera", hashlib.blake2b(today).digest(), rng.randbytes(4), rng.randbytes(4), k)
                got = door(on, v, x, s, sign(k, *s), k, today); res = k
            if got:
                back += 1
                if res != "nothing" and res not in counted: counted.add(res); allowed += 1
                assert back <= allowed, f"O1: {back} comebacks by {allowed} devices, wipes and leaked keys (the last: {how})"
                v.block(x); now(); pcs_used |= {pc_of[x]} if x in pc_of else set()
                if res == "plain" and on("a device that proves nothing needs a phone after a comeback"): v.guard = True
                if isinstance(res, bytes): v.burnt.add(res)
    # O3: what V has of two contacts on one phone looks like what V has of two on two phones
    rs = [v.marks[x][0] for x, _ in share if v.marks.get(x)]
    assert len(set(rs)) == len(rs), "O3: two contacts with one phone give the same mark"
    return back, allowed

if __name__ == "__main__":
    N = int(sys.argv[1]) if len(sys.argv) > 1 else 1_000
    rng = random.Random(3); hist = {}; tot = 0
    for _ in range(N):
        b, a = play(rng); hist[b] = hist.get(b, 0) + 1; tot += b
    print(f"{N} worlds of 60 days, about {1.5 * 59:.0f} tries each: no promise broken; comebacks a world {tot / N:.2f}, each with a device, a wipe or a leaked key of its own")
    def watch(blocks, seed):
        """a year of V's, then 90 days of somebody who opens the link daily and joins at 20 drawn minutes a day; blocks go on"""
        r = random.Random(seed); v = V(r, b"vera"); p = Phone(r, "t"); days = set(r.sample(range(455), blocks)); seen = []; diff = 0
        for v.day in range(455):
            before = v.bundle() if not seen else seen[-1]
            if v.day in days: v.put([(x, p.mark(x, b"vera")) for x in (r.randbytes(4) for _ in range(r.choice(DEVICES)))])
            if v.day < 365: continue
            seen.append(v.bundle())
            if seen[-1] != before: c = r.randrange(1440); lag = r.uniform(1, 10); diff += sum(c < r.randrange(1440) < c + lag for _ in range(20))
        cut = [{b[i:i + 8] for i in range(0, len(b), 8)} for b in seen]; steps = [len(b - a) for a, b in zip(cut, cut[1:])]
        return seen[0], len(cut[0] & cut[-1]), sum(s > 0 for s in steps), max(steps), diff
    for blocks in (0, 5, 30):
        w = [watch(blocks, s) for s in range(150)]; b = b"".join(x[0] for x in w); mean = lambda k: sum(x[k] for x in w) / len(w); sd = lambda k: (sum((x[k] - mean(k)) ** 2 for x in w) / len(w)) ** .5
        print(f"O4, O5: {blocks:2} blocked in 455 days: bits set {int.from_bytes(b, 'big').bit_count() / (8 * len(b)):.4f}; in 90 days {mean(1):.1f} of {SLOTS} places stay ({sd(1):.1f}), changes on {mean(2):.1f} days ({sd(2):.1f}), largest step {mean(3):.1f} ({sd(3):.1f}), joins with two lists {mean(4) / 1800:.3%}")
    for rule in RULES:
        rng = random.Random(3)
        for i in range(N):
            try: play(rng, rule)
            except AssertionError as e: print(f"without '{rule}': world {i}: {e}"); break
        else: print(f"without '{rule}': no promise broken")
