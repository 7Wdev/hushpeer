#!/usr/bin/env python3
"""Generates the scripts of this directory (README.md). Run with `python3 -I gen.py`."""

import os

HERE = os.path.dirname(os.path.abspath(__file__))
A, B, C = (bytes([x]) * 32 for x in (0xA1, 0xB2, 0xC3))
DEVICES = [("A1", A, 0x11, 0x21, 1, 0x31), ("B1", B, 0x13, 0x23, 7, 0x33)]
NOW = 1_764_000_000_000
HOUR = 3_600_000
FRAGMENTS = 19      # a contact setup, 7 176 B
CHUNKS = 6          # a text of 2 000 B, its object 2 013 or 2 021 B


class Script:
    def __init__(self, name, seed):
        self.name, self.t = name, NOW
        self.lines = ["hushpeer-m1-script 1", f"name {name}", f"seed {seed}", f"now {NOW}"]
        for d, acc, did, dik, spk_id, spk in DEVICES:
            self.lines.append(f"device {d} account {acc.hex()} device_id {bytes([did]).hex() * 16} dik_seed {bytes([dik]).hex() * 32} spk_id {spk_id} spk_seed {bytes([spk]).hex() * 32}")

    def op(self, s, wait=1):
        self.t += wait
        self.lines.append(f"{self.t} {s}")

    def note(self, s):
        self.lines.append(f"# {s}")

    def write(self):
        with open(os.path.join(HERE, self.name + ".hps"), "w", newline="\n") as f:
            f.write("\n".join(self.lines) + "\n")


def obj(link, n):
    """The label of a made-up object. Its `object_id` is worked out from it (M1b §13.2)."""
    return ((link * 0x9E3779B97F4A7C15 + n * 0xD1B54A32D192ED03) % (1 << 64)).to_bytes(8, "big").hex()


def pending_draw():
    s = Script("pending_draw", 64)
    s.op("setup A1 B1")
    s.note("a setup under way over link 1: 12 of its fragments")
    for i in range(12):
        s.op(f"deliver {i} B1 via link 1")
    s.note("the rest of that link's share, 1 to 20 pieces each, then five more: one of the link's own goes each time")
    for n in range(20):
        s.op(f"pieces B1 object {obj(1, n)} count 21 pieces {1 + 7 * n % 20} via link 1")
        if n >= 14:
            s.op("pending B1", 0)
    s.note("a contact's device brings 16 over a bound link, and two more")
    for n in range(18):
        s.op(f"pieces B1 object {obj(2, n)} count 3 pieces {1 + n % 2} via account {C.hex()}")
    s.op("pending B1", 0)
    s.note("two more links and somebody unknown until all 64 are taken, then ten more: one goes each time, none of the contact's")
    for n in range(32 + 10):
        via = f" via link {3 + n % 3}" if n % 4 else ""
        s.op(f"pieces B1 object {obj(3, n)} count 9 pieces {1 + 5 * n % 8}{via}")
        if n >= 31:
            s.op("pending B1", 0)
    s.note("the setup again, all of it, over another link; what B1 draws next comes after the bytes above")
    for i in range(FRAGMENTS):
        s.op(f"deliver {i} B1 via link 77")
    s.op("pending B1", 0)
    s.op(f"send B1 {A.hex()} text {b'hello'.hex()}")
    s.op(f"deliver {FRAGMENTS} A1")
    s.write()


def acc(n):
    return bytes([n]).hex() * 32


def pending_owner():
    s = Script("pending_owner", 66)

    def flood(kind, n, via, k=20):
        for i in range(n):
            s.op(f"pieces B1 object {obj(kind, i)} count {k} pieces {1 + i % 3} via {via}")

    x, y, z, u = (obj(50, n) for n in range(4))
    s.note("link 1 brings 2 pieces, a contact 3 more: the contact has it now, and link 1's flood never hits it")
    s.op(f"pieces B1 object {x} count 33 pieces 2 via link 1")
    s.op(f"pieces B1 object {x} count 33 pieces 5 via account {C.hex()}")
    flood(1, 24, "link 1")
    s.op("pending B1", 0)
    s.note("link 2 takes it over with 4 more; the contact's flood doesn't hit it")
    s.op(f"pieces B1 object {x} count 33 pieces 9 via link 2")
    flood(2, 24, f"account {C.hex()}")
    s.op("pending B1", 0)
    s.note("link 3 has its whole share and brings most of what link 4 began: it stays link 4's")
    s.op(f"pieces B1 object {y} count 33 pieces 1 via link 4")
    flood(3, 16, "link 3")
    s.op(f"pieces B1 object {y} count 33 pieces 6 via link 3")
    for i in range(8):
        s.op(f"pieces B1 object {obj(3, 100 + i)} count 20 pieces 1 via link 3")
    s.op("pending B1", 0)
    s.note("a tie changes nothing: link 5's flood doesn't hit it, link 4's may")
    s.op(f"pieces B1 object {z} count 33 pieces 1 via link 4")
    s.op(f"pieces B1 object {z} count 33 pieces 2 via link 5")
    flood(5, 20, "link 5")
    s.op("pending B1", 0)
    s.note("nobody is known to have brought it: the first who brings a new piece has it")
    s.op(f"pieces B1 object {u} count 33 pieces 3")
    s.op(f"pieces B1 object {u} count 33 pieces 4 via link 4")
    s.op("pending B1", 0)
    for i in range(24):
        s.op(f"pieces B1 object {obj(4, i)} count 20 pieces 1 via link 4")
        if i > 11:
            s.op("pending B1", 0)
    s.note("what B1 draws next comes after the bytes above")
    s.op("setup B1 A1")
    s.write()


def pending_accounts():
    s = Script("pending_accounts", 67)
    s.op("setup A1 B1")
    s.note("three accounts have the 48 places of accounts; a fourth takes one of theirs each time")
    for n in range(48):
        s.op(f"pieces B1 object {obj(1, n)} count 30 pieces {1 + n % 4} via account {acc(0x10 + n % 3)}")
    s.op("pending B1", 0)
    for n in range(6):
        s.op(f"pieces B1 object {obj(2, n)} count 30 pieces 1 via account {acc(0x20)}")
        s.op("pending B1", 0)
    s.note("no takeover makes a 49th: what link 9 began stays its own, and its own flood may hit it")
    s.op(f"pieces B1 object {obj(3, 99)} count 30 pieces 1 via link 9")
    s.op(f"pieces B1 object {obj(3, 99)} count 30 pieces 5 via account {acc(0x20)}")
    for n in range(40):
        s.op(f"pieces B1 object {obj(3, n)} count 30 pieces 1 via link 9")
        if n >= 14:
            s.op("pending B1", 0)
    s.note("a stranger's setup opens while everything is taken")
    for i in range(FRAGMENTS):
        s.op(f"deliver {i} B1 via link 77")
    s.op("pending B1", 0)
    s.note("after 72 h all go; then 48 accounts have one each, and the fifth of them brings another: a draw with one candidate")
    s.op("tick B1", 72 * HOUR + 1)
    s.op("pending B1", 0)
    for n in range(48):
        s.op(f"pieces B1 object {obj(4, n)} count 30 pieces 1 via account {acc(0x30 + n)}")
    s.op(f"pieces B1 object {obj(5, 0)} count 30 pieces 1 via account {acc(0x34)}")
    s.op("pending B1", 0)
    s.note("a 49th account: a draw among all 48")
    s.op(f"pieces B1 object {obj(5, 1)} count 30 pieces 1 via account {acc(0x90)}")
    s.op("pending B1", 0)
    s.op(f"send B1 {A.hex()} text {b'hello'.hex()}")
    s.op(f"deliver {FRAGMENTS} A1")
    s.write()


def pending_ends():
    s = Script("pending_ends", 68)
    s.op("setup A1 B1")
    s.op(f"send A1 {B.hex()} text {b'early'.hex()}")
    early = FRAGMENTS
    s.note("an envelope before its setup: held, then a duplicate, and after 72 h unseen again")
    s.op(f"deliver {early} B1")
    s.op(f"deliver {early} B1", 0)
    s.note("three objects: one gets nothing new, one a new piece after 50 h, one every 24 h")
    s.op(f"pieces B1 object {obj(1, 0)} count 30 pieces 1 via link 1", 0)
    s.op(f"pieces B1 object {obj(1, 1)} count 30 pieces 1 via link 1", 0)
    s.op(f"pieces B1 object {obj(1, 2)} count 30 pieces 1 via link 1", 0)
    s.op(f"pieces B1 object {obj(1, 2)} count 30 pieces 2 via link 1", 24 * HOUR)
    s.op(f"pieces B1 object {obj(1, 2)} count 30 pieces 3 via link 1", 24 * HOUR)
    s.op(f"pieces B1 object {obj(1, 1)} count 30 pieces 2 via link 1", 2 * HOUR)
    s.op("tick B1", 22 * HOUR)
    s.op("pending B1", 0)
    s.op(f"deliver {early} B1", 0)
    s.op("tick B1", 1)
    s.op("pending B1", 0)
    s.op(f"deliver {early} B1", 0)
    s.note("the first one's piece comes again: it is unseen, so it begins anew")
    s.op(f"pieces B1 object {obj(1, 0)} count 30 pieces 1 via link 1", 0)
    for k in range(4, 7):
        s.op(f"pieces B1 object {obj(1, 2)} count 30 pieces {k} via link 1", 24 * HOUR - (k == 4))
    s.note("144 h after its first piece an object ends, whatever came since")
    s.op("tick B1", 0)
    s.op("pending B1", 0)
    s.op("tick B1", 1)
    s.op("pending B1", 0)
    for i in range(FRAGMENTS):
        s.op(f"deliver {i} B1")
    s.op(f"deliver {early} B1")
    s.write()


def made_up_chunks():
    s = Script("made_up_chunks", 65)
    s.op("setup A1 B1")
    for i in range(FRAGMENTS):
        s.op(f"deliver {i} B1")
    ref = FRAGMENTS

    def text():
        nonlocal ref
        s.op(f"send A1 {B.hex()} text {'78' * 2000}")
        first = ref
        ref += CHUNKS + 1
        return list(range(first, first + CHUNKS)), first + CHUNKS

    s.note("five made-up chunks for one index before the real one: four are held, the fifth and the real one find no room")
    c, p = text()
    for k in range(5):
        s.op(f"deliver_changed {c[2]} B1 byte 100 xor {k + 1:02x}")
    for i in c:
        s.op(f"deliver {i} B1")
    s.note("with the pointer the made-up ones go; the real one comes again and the message opens")
    s.op(f"deliver {p} B1")
    s.op(f"deliver_changed {c[2]} B1 byte 100 xor 01")
    s.op(f"deliver {c[2]} B1")
    s.op(f"deliver {c[2]} B1")
    s.note("the pointer first: a changed chunk, one with another index, one with another count are not taken")
    c, p = text()
    s.op(f"deliver {p} B1")
    s.op(f"deliver_changed {c[0]} B1 byte 399 xor 80")
    s.op(f"deliver_changed {c[0]} B1 byte 18 xor 01")
    s.op(f"deliver_changed {c[0]} B1 byte 20 xor 01")
    for i in c:
        s.op(f"deliver {i} B1")
    s.note("one with another count before the pointer: held, and gone with the pointer")
    c, p = text()
    s.op(f"deliver_changed {c[5]} B1 byte 20 xor 01")
    for i in c:
        s.op(f"deliver {i} B1")
    s.op(f"deliver {p} B1")
    s.note("chunks without their pointer go after 72 h and may come again; with it they stay until 30 days after the last new one")
    c, p = text()
    for i in c[:3]:
        s.op(f"deliver {i} B1")
    s.op("tick B1", 72 * HOUR + 1)
    for i in c[:3]:
        s.op(f"deliver {i} B1")
    s.op(f"deliver {p} B1")
    s.op("tick B1", 30 * 24 * HOUR - 1)
    s.op(f"deliver {c[3]} B1")
    s.op("tick B1", 30 * 24 * HOUR)
    s.op(f"deliver {c[3]} B1")
    s.op("tick B1", 1)
    s.note("the pointer is gone: the same chunks are held once more, and nothing opens")
    for i in c:
        s.op(f"deliver {i} B1")
    s.write()


pending_draw()
pending_owner()
pending_accounts()
pending_ends()
made_up_chunks()
