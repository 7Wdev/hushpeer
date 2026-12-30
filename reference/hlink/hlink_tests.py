"""Tests for hlink.py (M6 s.3.4's list, as far as a model can): every byte of each message flipped
once (bits 01 and 80) never gives a link; random messages of each length never give one either;
kdf is M0's kdf_salted; the frames.

    python hlink_tests.py [flips|fuzz N|all]
"""
from __future__ import annotations

import random
import sys
from collections import Counter

import hlink as L
import prims as P


def pat(b, n):
    return bytes((b + i) & 0xFF for i in range(n))


S_D, S_A, E_D, X, E_A, ES = pat(0x10, 32), pat(0x30, 32), pat(0x50, 32), pat(0x70, 32), pat(0x90, 32), pat(0xB0, 64)
NOW = 1767225600000 + 7 * 60 * 1000
SEEN = L.adv_value(L.pub(S_A), L.slot_of(NOW))
fails = []


def check(name, ok):
    if not ok:
        fails.append(name)
        print("FAIL", name)


def run_with(m1x=None, m2x=None, m3x=None):
    """An honest run in which one message is replaced on its way. Returns which ends came up and
    the rule that stopped it."""
    d = L.Dialer(S_D, SEEN, E_D, X)
    a = L.Acceptor(S_A, E_A, ES)
    up = []
    try:
        m1 = d.message1()
        m2 = a.on_message1(m1x(m1) if m1x else m1)
        m3, kd = d.on_message2(m2x(m2) if m2x else m2, NOW)
        up.append("D")
        ka = a.on_message3(m3x(m3) if m3x else m3, NOW)
        up.append("A")
        return up, None
    except L.Refused as e:
        return up, e.rule


def flips():
    _, _, (m1, m2, m3), _, _ = L.handshake(S_D, S_A, E_D, X, E_A, ES, NOW, SEEN)
    for name, m, key in (("message 1", m1, "m1x"), ("message 2", m2, "m2x"), ("message 3", m3, "m3x")):
        rules = Counter()
        for i in range(len(m)):
            for mask in (0x01, 0x80):
                f = (lambda b, i=i, mask=mask: b[:i] + bytes([b[i] ^ mask]) + b[i + 1:])
                up, rule = run_with(**{key: f})
                if name == "message 3":
                    bad = "A" in up
                else:
                    bad = bool(up)
                check(f"{name} byte {i} ^ {mask:02x}: a link came up ({up})", not bad)
                rules[rule] += 1
        print(f"{name}: {2 * len(m)} flips, never a link; refused by {dict(rules)}")


def fuzz(n, seed=1):
    rng = random.Random(seed)
    rules = Counter()
    for _ in range(n):
        which = rng.randrange(3)
        size = rng.choice([L.FRAME * k for k in (1, 2, 3, 4)] + [rng.randrange(0, 2100)])
        junk = bytes(rng.randrange(256) for _ in range(size))
        if rng.random() < 0.5 and size >= 1:
            junk = b"\x01" + junk[1:]
        # sometimes keep the filling zero, so that the key work is reached
        lens = (L.LEN1, L.LEN2, L.LEN3)[which]
        if rng.random() < 0.5 and size > lens:
            junk = junk[:lens] + bytes(size - lens)
        up, rule = run_with(**{("m1x", "m2x", "m3x")[which]: (lambda b, j=junk: j)})
        bad = ("A" in up) if which == 2 else bool(up)
        check(f"fuzz message {which + 1}: a link came up", not bad)
        rules[(which + 1, rule)] += 1
    print(f"fuzz: {n} random messages, never a link")
    for k, v in sorted(rules.items(), key=str):
        print(f"  message {k[0]}: {k[1]}: {v}")


def basics():
    # kdf is M0's: with a zero salt it is prims.kdf_m0
    check("kdf = M0 kdf_salted", L.kdf(L.CHAIN, bytes(32), b"ikm", b"\x01") ==
          P.kdf_m0(L.CHAIN, b"ikm", b"\x01", 32))
    d, a, (m1, m2, m3), kd, ka = L.handshake(S_D, S_A, E_D, X, E_A, ES, NOW, SEEN)
    check("sizes", [len(m) for m in (m1, m2, m3)] == [1536, 1536, 512])
    check("keys", kd.d_to_a == ka.d_to_a and kd.a_to_d == ka.a_to_d and kd.link_secret == ka.link_secret)
    check("three keys differ", len({kd.d_to_a, kd.a_to_d, kd.link_secret}) == 3)
    check("peers", kd.peer_s == L.pub(S_A) and ka.peer_s == L.pub(S_D))
    check("A knows D's announcement", a.peer_adv[0] == L.adv_value(L.pub(S_D), L.slot_of(NOW)))
    for i in range(5):
        p = pat(i, 496)
        check("frame d->a", ka.inn.open(kd.out.seal(p)) == p)
        check("frame a->d", kd.inn.open(ka.out.seal(p)) == p)
    # no static value is on the air: s_D, s_A and their announcements don't occur in the messages
    air = m1 + m2 + m3
    for v in (L.pub(S_D), L.pub(S_A), SEEN, a.peer_adv[0]):
        check("nothing static on the air", air.find(v) < 0)
    # the same keys from fresh randomness never repeat a message byte string
    _, _, (n1, n2, n3), _, _ = L.handshake(S_D, S_A, pat(0x51, 32), pat(0x71, 32), pat(0x91, 32), pat(0xB1, 64), NOW, SEEN)
    check("two handshakes of the same two keys share no 16-byte run",
          not any(air[i:i + 16] in n1 + n2 + n3 for i in range(0, len(air) - 16, 8) if any(air[i:i + 16])))
    print("basics done")


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else "all"
    basics()
    if what in ("flips", "all"):
        flips()
    if what in ("fuzz", "all"):
        fuzz(int(sys.argv[2]) if len(sys.argv) > 2 and what == "fuzz" else 600)
    print("FAILURES:", len(fails))
    raise SystemExit(1 if fails else 0)
