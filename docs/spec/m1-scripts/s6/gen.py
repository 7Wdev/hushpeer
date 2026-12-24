#!/usr/bin/env python3
"""Generates the two scripts of this directory (README.md). Run with `python3 -I gen.py`."""

import os

HERE = os.path.dirname(os.path.abspath(__file__))
A, B, C = (bytes([x]) * 32 for x in (0xA1, 0xB2, 0xC3))
DEVICES = [("A1", A, 0x11, 0x21, 1, 0x31), ("B1", B, 0x13, 0x23, 7, 0x33)]
NOW = 1_764_000_000_000
HOUR = 3_600_000
FRAGMENTS = 19      # a contact setup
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
    """A made-up object id. Spread, so that the order of the ids is not the order of arrival."""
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
    s.note("the contact takes over an object of link 1; a full share takes over nothing")
    s.op(f"pieces B1 object {obj(2, 30)} count 4 pieces 1 via link 9")
    s.op(f"pieces B1 object {obj(2, 30)} count 4 pieces 3 via account {C.hex()}")
    s.op("pending B1", 0)
    s.note("the setup again, all of it, over another link; what B1 draws next comes after the bytes above")
    for i in range(FRAGMENTS):
        s.op(f"deliver {i} B1 via link 77")
    s.op("pending B1", 0)
    s.op(f"send B1 {A.hex()} text {b'hello'.hex()}")
    s.op(f"deliver {FRAGMENTS} A1")
    s.note("72 h after its last new fragment an object goes")
    s.op("tick B1", 72 * HOUR)
    s.op("pending B1", 0)
    s.op("tick B1", HOUR)
    s.op("pending B1", 0)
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
    s.op(f"deliver_changed {c[0]} B1 byte 400 xor 80")
    s.op(f"deliver_changed {c[0]} B1 byte 19 xor 01")
    s.op(f"deliver_changed {c[0]} B1 byte 21 xor 01")
    for i in c:
        s.op(f"deliver {i} B1")
    s.note("one with another count before the pointer: held, and gone with the pointer")
    c, p = text()
    s.op(f"deliver_changed {c[5]} B1 byte 21 xor 01")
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
made_up_chunks()
