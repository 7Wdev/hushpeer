"""Who is stopped when a blocked person comes back? (blocking-draft.md, section 6)

A blocked person with a few devices, some of which were taken off the account before the block, does
what people do: deletes the app, resets a phone, signs in elsewhere, makes a new account, buys a
phone. Then an account of theirs opens a fresh link of the blocker. Unchanged apps. Four designs:

  account   today: the account alone is blocked
  answer    marks come from each device that hears of the block (the draft of the morning)
  hybrid    marks of every device the account ever had are at the blocker since they became contacts,
            from two numbers (this installation, the hardware), an account is checked with every
            device it was ever on, and one that is stopped is told, so its other devices are marked too
  backup    the same, and a random number in the person's own Apple or Google backup, which comes along
            to a new phone and back to an erased one

The model looks for holes. It says nothing about how often people do these things.
"""
import random, itertools, collections

HW_SURVIVES = {"android": 0.97, "pc": 0.97, "iphone": 0.0}  # assumed: a hardware number is there and stays
CLOUD_ON = 0.7      # assumed: the phone's own backup is on, and brought to the next phone
NEW_CLOUD = 0.2     # assumed: a phone set up with another Apple or Google account than the last one

class Dev:
    n = itertools.count()
    def __init__(s, rng):
        s.kind = rng.choices(["android", "iphone", "pc"], [6, 2, 2])[0]
        s.hw = ("hw", next(Dev.n)) if rng.random() < HW_SURVIVES[s.kind] else None
        s.inst = ("in", next(Dev.n)); s.acc = None; s.online = rng.random() < 0.7
        s.cloud = None                      # set by the person: whose backup this phone uses
        s.told = False                      # a note on the device itself: blocked here
        s.body = next(Dev.n)                # the thing itself: what really happened, for the table only
    def marks(s, hybrid): return {m for m in ([s.inst, s.hw, s.cloud] if hybrid else [s.inst]) if m}
    def reset(s): s.inst = ("in", next(Dev.n)); s.acc = None; s.told = False

class Acc:
    n = itertools.count()
    def __init__(s): s.id = next(Acc.n); s.marks = set(); s.told = False; s.bodies = set()
    def on(s, d, hybrid): d.acc = s; s.bodies.add(d.body); s.marks |= d.marks(hybrid); s.told |= d.told; d.told |= s.told

def life(design, rng):
    hy = design in ("hybrid", "backup")
    clouds = {}
    def setup(d, first=False):              # a phone is set up: which backup does it use?
        if d.kind == "pc": return
        if d.kind not in clouds or (not first and rng.random() < NEW_CLOUD): clouds[d.kind] = ("cl", next(Dev.n))
        d.id = clouds[d.kind]; d.cloud = d.id if design == "backup" and rng.random() < CLOUD_ON else None
    tom = Acc(); devs = [Dev(rng) for _ in range(rng.choice([1, 1, 2, 3]))]
    for d in devs: setup(d, True); tom.on(d, hy)
    if len(devs) > 1 and rng.random() < 0.4: devs[0].acc = None        # taken off before the block
    blocked, marks = {tom.id}, set(tom.marks) if hy else set()
    def hears(d):
        if d.acc is tom or (d.acc and d.acc.told):
            d.acc.told = d.told = True
            if hy: marks.update(d.acc.marks)
            elif design == "answer": marks.update(d.marks(False))
    for d in devs:
        if d.online: hears(d)
    did, accs = [], [tom]
    for _ in range(rng.randint(1, 5)):
        d = rng.choice(devs); a = rng.choice(["reinstall", "reset", "sign in", "new account", "buy", "online"])
        did.append(a)
        if a == "reinstall": (setattr(d, "acc", None), d.kind == "iphone" and (setattr(d, "inst", ("in", next(Dev.n))), setattr(d, "told", False)))
        elif a == "reset": d.reset(); setup(d)
        elif a == "sign in": rng.choice(accs).on(d, hy); hears(d)
        elif a == "new account": n = Acc(); accs.append(n); n.on(d, hy)
        elif a == "buy": devs.append(Dev(rng)); setup(devs[-1])
        else: hears(d)
        # who opens a link of the blocker's and is stopped hears of it, and so does the account
        if hy and d.acc and rng.random() < 0.5 and (d.marks(True) | d.acc.marks) & marks: d.acc.told = d.told = True; marks.update(d.acc.marks)
    d = rng.choice(devs)
    if d.acc is None: n = Acc(); n.on(d, hy)
    stopped = d.acc.id in blocked or (design != "account" and (bool((d.marks(hy) | (d.acc.marks if hy else set())) & marks) or (d.told or d.acc.told)))
    # what really happened, the same for all three designs
    mine = d.acc.bodies | {d.body}
    if d.acc is tom: why = "1 the blocked account"
    elif mine & tom.bodies:
        kept = any(x.hw for x in devs if x.body in mine & tom.bodies)
        why = "2 new account, device in common, has a hardware number" if kept else "3 new account, device in common, no hardware number"
    elif any(mine & a.bodies and a.bodies & tom.bodies for a in accs[1:]): why = "4 shares a device only with another new account"
    else:
        ids = {getattr(x, "id", None) for x in devs if x.body in tom.bodies} - {None}
        why = "5 new account, new phone, the same Apple or Google account" if getattr(d, "id", None) in ids else "6 new account, new phone, nothing in common"
    return stopped, why, did

if __name__ == "__main__":
    for design in ("account", "answer", "hybrid", "backup"):
        rng = random.Random(7); c = collections.Counter()
        for _ in range(200_000):
            s, why, _ = life(design, rng); c[why, s] += 1; c["all", s] += 1
        for w in sorted({w for w, _ in c}):
            t = c[w, True] + c[w, False]; print(f"{design:8} {w:58} {t:7}  stopped {100 * c[w, True] / t:5.1f} %")
