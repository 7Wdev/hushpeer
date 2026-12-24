#!/usr/bin/env python3
"""Generates the scripts of this directory (README.md). Run with `python3 -I gen.py`.

Inputs only. The generator knows how many envelopes a line emits and nothing about results."""

import os

HERE = os.path.dirname(os.path.abspath(__file__))
A, B, C = (bytes([x]) * 32 for x in (0xA1, 0xB2, 0xC3))
DEVICES = {
    "A1": (A, 0x11, 0x21, 1, 0x31),
    "B1": (B, 0x13, 0x23, 7, 0x33),
    "C1": (C, 0x15, 0x25, 9, 0x35),
}
NOW = 1_764_000_000_000
MIN = 60_000
HOUR = 60 * MIN
SETUP = 19          # fragments of a contact setup, 7 176 B
REQUEST = 25        # of a contact request, 9 326 B
PSK = "5a" * 32


class Script:
    def __init__(self, name, seed, devices=("A1", "B1")):
        self.name, self.t, self.n = name, NOW, 0
        self.lines = ["hushpeer-m1-script 1", f"name {name}", f"seed {seed}", f"now {NOW}"]
        for d in devices:
            acc, did, dik, spk_id, spk = DEVICES[d]
            self.lines.append(f"device {d} account {acc.hex()} device_id {bytes([did]).hex() * 16} dik_seed {bytes([dik]).hex() * 32} spk_id {spk_id} spk_seed {bytes([spk]).hex() * 32}")

    def op(self, s, wait=1):
        self.t += wait
        self.lines.append(f"{self.t} {s}")

    def emits(self, s, n, wait=1):
        """A line that emits `n` envelopes: their numbers."""
        self.op(s, wait)
        self.n += n
        return list(range(self.n - n, self.n))

    def setup(self, a, b):
        return self.emits(f"setup {a} {b}", SETUP)

    def invite(self, a, b):
        body = bytes([2, 1]) + DEVICES[a][0] + bytes(99 - 34) + bytes([0x7E]) * 32 + bytes(936 - 131)
        return self.emits(f"invite_setup {a} {b} psk {PSK} body {body.hex()}", REQUEST)

    def text(self, a, account, text, n=1):
        return self.emits(f"send {a} {account.hex()} text {text.hex()}", n)

    def note(self, s):
        self.lines.append(f"# {s}")

    def pending(self, d="B1"):
        self.op(f"pending {d}", 0)

    def write(self):
        with open(os.path.join(HERE, self.name + ".hps"), "w", newline="\n") as f:
            f.write("\n".join(self.lines) + "\n")


def label(kind, n):
    return ((kind * 0x9E3779B97F4A7C15 + n * 0xD1B54A32D192ED03) % (1 << 64)).to_bytes(8, "big").hex()


def before_fragment_0():
    s = Script("before_fragment_0", 801)
    f = s.setup("A1", "B1")
    s.note("link 1 brings 6 real fragments, link 2 the same places made up, five for each of the first two: the fifth finds no room")
    for i in range(1, 7):
        s.op(f"deliver {f[i]} B1 via link 1")
    for i in range(1, 3):
        for k in range(1, 6):
            s.op(f"deliver_changed {f[i]} B1 byte 200 xor {k:02x} via link 2")
    for i in range(3, 9):
        s.op(f"deliver_changed {f[i]} B1 byte 399 xor 80 via link 2")
    s.note("a contact has real ones too, and one comes from nobody known; a real one over a second link is a duplicate")
    for i in (7, 8):
        s.op(f"deliver {f[i]} B1 via account {C.hex()}")
    s.op(f"deliver {f[9]} B1")
    s.op(f"deliver {f[1]} B1 via link 3")
    s.pending()
    s.note("a fragment 0 with another object_id, count or length doesn't come in, and ends nothing")
    for at, x in ((1, "01"), (10, "01"), (11, "40"), (12, "01"), (13, "01"), (399, "01")):
        s.op(f"deliver_changed {f[0]} B1 byte {at} xor {x} via link 2")
    s.pending()
    s.note("the real fragment 0 from link 4: one object is left, link 1's, with everything that fits the list")
    s.op(f"deliver {f[0]} B1 via link 4")
    s.pending()
    s.note("now a made-up one is refused at once, one that went may come again and is refused, and an index beyond count is, too")
    s.op(f"deliver_changed {f[10]} B1 byte 200 xor 01 via link 2")
    s.op(f"deliver_changed {f[1]} B1 byte 200 xor 01 via link 2")
    s.op(f"deliver_changed {f[10]} B1 byte 9 xor 10 via link 2")
    s.note("an index beyond every object")
    s.op(f"deliver_changed {f[10]} B1 byte 9 xor 2b via link 2")
    s.note("link 1's own flood may hit it, link 4's doesn't")
    for n in range(20):
        s.op(f"pieces B1 object {label(1, n)} count 20 pieces 19 via link 4")
    s.pending()
    for i in range(10, SETUP):
        s.op(f"deliver {f[i]} B1 via link 5")
    s.pending()
    s.op(f"deliver {s.text('A1', B, b'hello')[0]} B1")
    s.note("what B1 draws next comes after the bytes above")
    s.setup("B1", "A1")
    s.write()


def merge_owner():
    s = Script("merge_owner", 802)
    s.note("three bringers, two fragments each: a tie goes to whoever's first came first, and the fragment 0 counts")
    o = f"pieces B1 object {label(2, 0)} count 9"
    s.op(f"{o} pieces 1-2 via link 1")
    s.op(f"{o} pieces 3-4 via account {C.hex()}")
    s.op(f"{o} pieces 5-5 via link 2")
    s.op(f"{o} pieces 1 via link 2")
    s.pending()
    s.note("copies don't count: link 3 brings again what link 1 has, and then fragment 0")
    o = f"pieces B1 object {label(2, 1)} count 9"
    s.op(f"{o} pieces 1-3 via link 1")
    s.op(f"{o} pieces 1-4 via link 3")
    s.op(f"{o} pieces 1 via link 3")
    s.pending()
    s.note("made-up ones that came first don't fit the list and don't count")
    o = f"pieces B1 object {label(2, 2)} count 9"
    s.op(f"{o} pieces 1-6 wrong 01 via link 4")
    s.op(f"{o} pieces 5-6 via link 1")
    s.op(f"{o} pieces 1 via link 4")
    s.pending()
    s.note("what nobody is known to have brought counts for nobody")
    o = f"pieces B1 object {label(2, 3)} count 9"
    s.op(f"{o} pieces 1-5")
    s.op(f"{o} pieces 1 via link 5")
    o = f"pieces B1 object {label(2, 4)} count 9"
    s.op(f"{o} pieces 1-5")
    s.op(f"{o} pieces 1")
    s.pending()
    s.note("each of these links fills its share, and what it owns may go; from the fourth on all 64 are taken, and what other links own may go too")
    for link in range(1, 6):
        for n in range(17):
            s.op(f"pieces B1 object {label(10 + link, n)} count 9 pieces {1 + n % 8} via link {link}")
        s.pending()
    s.note("what B1 draws next comes after the bytes above")
    s.setup("B1", "A1")
    s.write()


def merge_place():
    s = Script("merge_place", 803)
    s.note("link 1's share is full; it brings the fragment 0 of what link 2 has begun: link 2's place goes over, nothing is drawn")
    s.op(f"pieces B1 object {label(3, 0)} count 9 pieces 1-3 via link 2")
    for n in range(1, 17):
        s.op(f"pieces B1 object {label(3, n)} count 9 pieces {1 + n % 8} via link 1")
    s.op(f"pieces B1 object {label(3, 0)} count 9 pieces 1 via link 1")
    s.pending()
    s.note("the same with one fragment of link 3: a tie, and link 3's came first")
    s.op(f"pieces B1 object {label(3, 20)} count 9 pieces 3-3 via link 3")
    s.op(f"pieces B1 object {label(3, 20)} count 9 pieces 1 via link 1")
    s.pending()
    s.note("what link 3 has doesn't fit the list: link 1 owns it with fragment 0 alone, and one of its own goes")
    s.op(f"pieces B1 object {label(3, 21)} count 9 pieces 3-3 wrong 01 via link 3")
    s.op(f"pieces B1 object {label(3, 21)} count 9 pieces 1 via link 1")
    s.pending()
    s.note("four links have the same setup, a few fragments each: they weigh as much together as one with all of them")
    for link in range(4, 8):
        s.op(f"pieces B1 object {label(3, 22)} count 20 pieces {1 + 4 * (link - 4)}-{4 * (link - 3)} via link {link}")
    for link in range(8, 11):
        for n in range(16):
            s.op(f"pieces B1 object {label(20 + link, n)} count 9 pieces 1-1 via link {link}")
    s.pending()
    s.op(f"pieces B1 object {label(3, 22)} count 20 pieces 1 via link 11")
    s.pending()
    s.note("complete when its fragment 0 comes: no place, no draw, though all are taken; and one of a single fragment")
    s.op(f"pieces B1 object {label(3, 23)} count 4 pieces 1-3 via link 9")
    s.op(f"pieces B1 object {label(3, 23)} count 4 pieces 1 via link 12")
    s.pending()
    s.op("pieces B1 object 0000000000000001 count 1 pieces 1 type 16 via link 12")
    s.pending()
    s.note("what B1 draws next comes after the bytes above")
    s.setup("B1", "A1")
    s.write()


def unchecked_limits():
    s = Script("unchecked_limits", 804)
    s.note("64 fragments of one object from one link, 4 for each index; then no more, but another link has room")
    o = f"pieces B1 object {label(4, 0)} count 33"
    for k in range(4):
        s.op(f"{o} pieces 1-16 wrong {k + 1:02x} via link 1")
    s.op(f"{o} pieces 16-17 via link 1")
    s.op(f"{o} pieces 16-17 via link 2")
    s.pending()
    s.note("with fragment 0 all that is made up goes; what found no room comes again")
    s.op(f"{o} pieces 1 via link 3")
    s.pending()
    s.op(f"{o} pieces 17-32 via link 1")
    s.pending()
    s.note("times: every kept fragment is new for 72 h, a second one for an index too, and after 144 h it ends all the same")
    o = f"pieces B1 object {label(4, 1)} count 33"
    q = f"pieces B1 object {label(4, 2)} count 33"
    s.op(f"{o} pieces 1-1 via link 1")
    s.op(f"{q} pieces 1-1 via link 1", 0)
    s.op(f"{o} pieces 1-1 wrong 01 via link 1", 48 * HOUR)
    s.op("tick B1", 24 * HOUR + 1)
    s.pending()
    s.op(f"{o} pieces 1-1 wrong 02 via link 1", 40 * HOUR)
    s.op("tick B1", 32 * HOUR - 1)
    s.pending()
    s.op("tick B1", 1)
    s.pending()
    s.note("the times of a merged object: its first is the earliest that stays, whoever brought an earlier one that doesn't")
    o = f"pieces B1 object {label(4, 3)} count 33"
    s.op(f"{o} pieces 1-1 wrong 01 via link 1")
    s.op(f"{o} pieces 2-2 via link 2", 10 * HOUR)
    s.op(f"{o} pieces 1 via link 3", 50 * HOUR)
    for k in range(2):
        s.op(f"{o} pieces {3 + k}-{3 + k} via link 2", 40 * HOUR)
    s.op("tick B1", 14 * HOUR)
    s.pending()
    s.op("tick B1", 1)
    s.pending()
    s.write()


def types_and_tags():
    s = Script("types_and_tags", 805, ("A1", "B1", "C1"))
    f = s.setup("A1", "B1")
    r = s.text("A1", B, b"first")[0]
    s.note("no device has a row for an invite's or a reply tag yet; all but the device tag are wrong for a setup and a message")
    for under in ("account", "invite", "reply", "lan"):
        s.op(f"deliver {f[0]} B1 under {under}")
        s.op(f"deliver {r} B1 under {under}")
    for i in f:
        s.op(f"deliver {i} B1 under device")
    s.op(f"deliver {r} B1 under device")
    s.note("each type under each kind of tag")
    kinds = ("device", "account", "invite", "reply", "lan")

    def each(d, n):
        for t in ("13", "14", "15", "16"):
            for u, under in enumerate(kinds):
                count = 1 if t == "16" else 2
                s.op(f"pieces {d} object {label(n, u)} count {count} pieces 1 type {t} under {under}")
        s.pending(d)

    each("B1", 50)
    s.note("C1 asks B1: B1 has the invite tag now and no LAN tag, C1 a reply tag")
    q = s.invite("C1", "B1")
    s.op(f"deliver {q[0]} B1 under device")
    for i in q:
        s.op(f"deliver {i} B1")
    each("B1", 51)
    each("C1", 52)
    s.note("a message and content under the tags of a request and of its answer")
    s.op(f"deliver {s.text('C1', B, b'under the invite')[0]} B1 under invite")
    s.op(f"deliver {s.text('B1', C, b'under the reply')[0]} C1 under reply")
    long = s.text("C1", B, b"x" * 1000, 4)
    for i in long[:3]:
        s.op(f"deliver {i} B1 under invite")
    s.op(f"deliver {long[3]} B1 under invite")
    long = s.text("B1", C, b"y" * 1000, 4)
    s.op(f"deliver {long[3]} C1 under reply")
    s.note("a chunk goes under every tag but the LAN one: an own device sends its chunks under the other's device tag")
    s.op(f"deliver {long[0]} C1 under lan")
    s.op(f"deliver {long[1]} C1 under device")
    for i in long[:3]:
        s.op(f"deliver {i} C1 under reply")
    s.note("the type byte changed: the tag stays that of the type as emitted; no older layout is read as a new one")
    r = s.text("A1", B, b"changed")[0]
    for x in ("01", "02", "03", "10", "11", "16"):
        s.op(f"deliver_changed {r} B1 byte 0 xor {x}")
    s.op(f"deliver {r} B1")
    s.note("a type without index 1, and a count that isn't the smallest")
    s.op(f"deliver_changed {f[0]} B1 byte 0 xor 05")
    s.op(f"deliver_changed {f[1]} B1 byte 0 xor 05")
    s.write()


def places_of_requests():
    s = Script("places_of_requests", 806, ("A1", "B1", "C1"))
    f = s.setup("A1", "B1")
    for i in f[:12]:
        s.op(f"deliver {i} B1 via link 1")
    q = s.invite("C1", "B1")
    s.note("who has the public link: 16 requests over each of two links, then more; the setup is never touched")
    for link in (1, 2):
        for n in range(16):
            s.op(f"pieces B1 object {label(60 + link, n)} count 25 pieces {1 + 5 * n % 24} type 14 via link {link}")
    s.pending()
    for n in range(4):
        s.op(f"pieces B1 object {label(63, n)} count 25 pieces 1 type 14 via link 1")
        s.pending()
    s.note("an account counts like a link here: a third bringer takes the place of any of the 32")
    for n in range(4):
        s.op(f"pieces B1 object {label(64, n)} count 25 pieces 2-3 type 14 via account {C.hex()}")
        s.pending()
    s.note("the 64 fill up beside them")
    for n in range(17):
        s.op(f"pieces B1 object {label(65, n)} count 9 pieces 1 via link 3")
    s.pending()
    s.note("a real request gets through, and the setup")
    for i in q:
        s.op(f"deliver {i} B1 via link 4")
    for i in f[12:]:
        s.op(f"deliver {i} B1 via link 1")
    s.pending()
    s.note("after 72 h all are gone")
    s.op("tick B1", 72 * HOUR + 1)
    s.pending()
    s.setup("B1", "A1")
    s.write()


def held_under_invite():
    s = Script("held_under_invite", 807, ("A1", "B1", "C1"))
    q = s.invite("C1", "B1")
    s.note("one request of somebody else's: from here on B1 has the invite tag")
    r = s.text("C1", B, b"early")[0]
    s.note("made-up messages under it: 64 from one link, a 65th finds no room, another link has its own; 128 in all")
    for k in range(1, 66):
        s.op(f"deliver_changed {r} B1 byte 5 xor {k:02x} via link 1 under invite")
    for k in range(66, 130):
        s.op(f"deliver_changed {r} B1 byte 5 xor {k:02x} via account {A.hex()} under invite")
    s.op(f"deliver {r} B1 via link 3 under invite")
    s.op(f"deliver_changed {r} B1 byte 5 xor ff via link 3 under invite")
    s.note("nobody's count towards the whole only, and a contact's messages have their own places")
    f = s.setup("A1", "B1")
    e = s.text("A1", B, b"before the setup")[0]
    s.op(f"deliver {e} B1 via link 1")
    for i in f:
        s.op(f"deliver {i} B1 via link 1")
    s.note("after 72 h there is room; the joiner's message and then its request")
    s.op("tick B1", 72 * HOUR + 1)
    s.op(f"deliver {r} B1 via link 1 under invite")
    for i in q:
        s.op(f"deliver {i} B1 via link 1")
    s.note("chunks without their pointer: 750 from one link, 1 500 in all")
    # six chunks, then the copy of the request, whose time has come (§3.7 rule 4), then the pointer
    long = s.text("C1", B, b"z" * 2000, 6 + REQUEST + 1)
    chunks = long[:6]
    n = 0
    for link in (1, 2, 3):
        for k in range(1, 126 if link < 3 else 2):
            for i in chunks:
                n += 1
                s.op(f"deliver_changed {i} B1 byte {4 + link} xor {k:02x} via link {link} under invite")
        s.op(f"deliver_changed {chunks[0]} B1 byte 9 xor {link:02x} via link {link} under invite")
    s.note("the same under the account's tag has room, and all of it opens with the pointer")
    for i in chunks:
        s.op(f"deliver {i} B1 under account")
    s.op(f"deliver {long[-1]} B1 under invite")
    s.write()


def copies_drawn():
    s = Script("copies_drawn", 808, ("A1", "B1"))
    s.note("nobody answers: when each copy goes is drawn, up to a quarter more than 10, 20, 40 ... minutes; it is seen to the minute here")
    s.op("setup A1 B1")
    s.op(f"send A1 {B.hex()} text {b'anybody there'.hex()}")
    t = 0
    for step in range(300):
        s.op("tick A1", MIN)
    for step in range(480):
        s.op("tick A1", 10 * MIN)
    s.write()


for make in (before_fragment_0, merge_owner, merge_place, unchecked_limits, types_and_tags, places_of_requests, held_under_invite, copies_drawn):
    make()
