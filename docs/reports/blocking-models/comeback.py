"""Which comebacks does the block's note catch, and why not the others? (docs/spec/M5c-blocking.md, section 5)

Somebody with one to three devices is blocked, then deletes the app, resets a phone, signs in
elsewhere, makes accounts, buys phones. At the end an account of theirs opens a new link of the
blocker's. Unchanged apps. The note lies in the blocked account and in a safe place of each device
that heard of the block; it comes along with the phone's own backup; an account that is made on a
device with the note takes it, one that only signs in there doesn't.

Others use the same devices now and then (a sister, a buyer of the old phone), and open links as well.
A changed app is as if there were no note: that is door.py's part.
"""
import random, itertools, collections, sys

BACKUP = 0.7       # assumed: the phone's own backup is on, encrypted end to end, and brought along
NEW_CLOUD = 0.2    # assumed: a phone is set up with another Apple or Google account than the last one
KINDS = {"Android": 5, "Android without Google": 1, "iPhone": 2, "PC": 2}

class Dev:
    n = itertools.count()
    def __init__(s, rng):
        s.kind = rng.choices(list(KINDS), list(KINDS.values()))[0]; s.id = next(Dev.n)
        s.cloud = None; s.backup = False; s.acc = None; s.note = False; s.online = rng.random() < 0.7
        s.why = "this device never heard of the block"

class Acc:
    n = itertools.count()
    def __init__(s): s.id = next(Acc.n); s.note = False; s.devs = set()

def life(rng):
    clouds, notes = {}, set()                      # the person's Apple and Google accounts; which hold the note
    def setup(d, first=False):
        d.backup = False
        if d.kind in ("PC", "Android without Google"): return
        if d.kind not in clouds or (not first and rng.random() < NEW_CLOUD): clouds[d.kind] = next(Dev.n)
        d.cloud = clouds[d.kind]; d.backup = rng.random() < BACKUP
        if d.backup and d.cloud in notes: d.note, d.why = True, "note there"
    def keep(d):
        d.note, d.why = True, "note there"
        if d.backup: notes.add(d.cloud)
    def on(a, d, made=False):
        d.acc = a; a.devs.add(d.id)
        if a.note: keep(d)
        if made and d.note: a.note = True
    def hears(d):
        if d.acc is tom: tom.note = True; keep(d)
    def lose(d, how):
        if d.note: d.note, d.why = False, how
    tom = Acc(); devs = [Dev(rng) for _ in range(rng.choice([1, 1, 2, 3]))]
    for d in devs: setup(d, True); on(tom, d)
    if len(devs) > 1 and rng.random() < 0.4: devs[0].acc = None      # taken off before the block
    for d in devs:
        if d.online: hears(d)
    accs = [tom]
    for _ in range(rng.randint(1, 5)):
        d = rng.choice(devs); a = rng.choice(["reinstall", "reset", "sign in", "new", "buy", "online"])
        if a == "reinstall":
            d.acc = None
            if d.kind.startswith("Android") and not d.backup: lose(d, "app deleted, Android without a backup")
        elif a == "reset": d.acc = None; lose(d, "reset, and no backup brought back"); setup(d)
        elif a == "sign in": x = rng.choice(accs); on(x, d); hears(d)
        elif a == "new": x = Acc(); accs.append(x); on(x, d, True)
        elif a == "buy": devs.append(Dev(rng)); setup(devs[-1])
        else: hears(d)
    d = rng.choice(devs)
    # somebody else, with an account of their own from elsewhere, signs in there for once
    guest = Acc(); before = d.acc; on(guest, d); d.acc = before
    if d.acc is None: on(Acc(), d, True)
    if d.acc is tom: who = "1 the blocked account, on any device"
    elif (d.acc.devs | {d.id}) & tom.devs: who = "2 new account, on a device the blocked one was on"
    elif d.cloud and d.cloud in {x.cloud for x in devs if x.id in tom.devs}: who = "3 new account, new phone, same Apple or Google account"
    else: who = "4 new account, new phone, nothing in common"
    return d.acc is tom or d.note or d.acc.note, who, d.kind, d.why, guest.note

if __name__ == "__main__":
    runs = int(sys.argv[1]) if len(sys.argv) > 1 else 200_000
    rng = random.Random(7); c, why, kind, guests = collections.Counter(), collections.Counter(), collections.Counter(), 0
    for _ in range(runs):
        stop, who, k, w, g = life(rng); c[who, stop] += 1; guests += g
        if who[0] == "2": why[w, stop] += 1; kind[k, w, stop] += 1
    def show(name, t, f): print(f"{name:62} {t + f:7} lives, stopped {100 * t / (t + f):5.1f} %")
    for w in sorted({w for w, _ in c}): show(w, c[w, True], c[w, False])
    print("row 2, by what happened on that device:")
    for w in sorted({w for w, _ in why}): show("  " + w, why[w, True], why[w, False])
    print("row 2, told there and the app only deleted or a new account made, by system:")
    for k in KINDS:
        ws = ("note there", "app deleted, Android without a backup")
        show("  " + k, sum(kind[k, w, True] for w in ws), sum(kind[k, w, False] for w in ws))
    print("a guest's own account that took the note along:", guests)
    assert not guests and not why["note there", False] and not c["1 the blocked account, on any device", False]
