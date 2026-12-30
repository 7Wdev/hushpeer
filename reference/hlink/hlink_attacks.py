"""Attacks on HLink as M6-bluetooth.md s.3 (51af7b8f) writes it, with s.4.1, s.5 and s.6 where
they meet it. The byte-level ones (somebody in the middle, replays, mixed messages, counters) are
rows of m6-hlink.kat (hlink_vectors.py); this file works out the rest.

    python hlink_attacks.py dedupe [N]     both dial at once: does s.6.2 keep one link on both sides?
    python hlink_attacks.py skew           a clock that is behind or ahead against the D check
    python hlink_attacks.py nonce          what a repeated counter gives a listener
    python hlink_attacks.py filter         what a listener counts after a link comes up
    python hlink_attacks.py stall          places held by somebody who stalls (by s.6.1's rules)
    python hlink_attacks.py wrongclock     a clock off by whole quarter hours, with and without the
                                           slot in D (orch's variant, 2026-12-31)
"""
from __future__ import annotations

import math
import random
import sys

import hlink as L
import prims as P


def pat(b, n):
    return bytes((b + i) & 0xFF for i in range(n))


# --- both dial at once ---------------------------------------------------------------------------
def dedupe(n=20000, seed=1):
    """X and Y dial each other at once; two links, each side knows both s (s.6.2: "the one dialed
    by the lower D stays"). Each side works the two D values out by its own clock's slot (its own
    announcement, and the peer's as s.3.3 lets A compute it). Near a quarter hour, with clocks
    apart by `skew`, the two may use different slots. Outcomes: both keep the same link (good),
    each keeps the one the other closes (no link), or both keep both."""
    rng = random.Random(seed)
    out = {}
    for skew_s in (0.5, 2, 10, 60):
        res = {"same": 0, "none": 0, "both": 0}
        for _ in range(n):
            # the moment the two links are up, within 5 s of a quarter hour, by real time
            t = (1767225600 + 900 * rng.randrange(1000) + rng.uniform(-5, 5)) * 1000
            off_x, off_y = 0.0, rng.choice((-1, 1)) * skew_s * 1000
            sx, sy = pat(rng.randrange(256), 32), pat(rng.randrange(256), 32)
            px, py = L.pub(sx), L.pub(sy)

            def keep(own_clock):
                sl = L.slot_of(int(own_clock))
                dx, dy = L.adv_value(px, sl), L.adv_value(py, sl)
                return "X" if dx < dy else "Y"          # the link that this one dialed stays
            kx, ky = keep(t + off_x), keep(t + off_y)
            res["same" if kx == ky else ("none" if kx == "X" and ky == "Y" else "both")] += 1
            # by s_pub, which no slot touches: the same on both sides always
        out[skew_s] = res
        print(f"clocks {skew_s:>4} s apart, links up within 5 s of a quarter hour, {n} pairs: "
              f"the same link kept {res['same']}, no link left {res['none']}, both kept {res['both']}")
    print("by s_pub (\"the one dialed by the lower s stays\"): the same on both sides in every case, as both "
          "hold both s exactly")
    return out


# --- clocks against the D check --------------------------------------------------------------------
def skew():
    """D checks s_A against the announcement "for the current or the previous quarter hour" by its
    own clock (CHOICE 7). A announces by its own clock (s.5)."""
    sa = pat(0x30, 32)
    pa = L.pub(sa)
    print("A's clock against D's | share of each quarter hour in which D refuses A's new announcement")
    for d_s in (-600, -60, -10, -1, 0, 1, 10, 60, 600, 900, 1800):
        bad = 0
        steps = 900
        for i in range(steps):
            real = 1767225600 + 900 * 7 + i                  # a quarter hour, second by second
            a_clock, d_clock = real + d_s, real
            seen = L.adv_value(pa, a_clock // 900)            # what A announces now
            sl = d_clock // 900
            ok = any(L.adv_value(pa, sl + k) == seen for k in (0, -1))
            bad += not ok
        print(f"  A {d_s:+6d} s | {100 * bad / steps:5.1f} %"
              + ("   (A ahead: refused for that long after each of A's changes)" if 0 < d_s < 900 else "")
              + ("   (never: A behind by less than a quarter hour)" if -900 < d_s <= 0 else ""))
    print("With slots now-1, now and now+1 accepted, A up to a quarter hour ahead is always taken; "
          "the 64-bit check gets 3 tries in place of 2.")


# --- a repeated counter ---------------------------------------------------------------------------
def nonce():
    _, _, _, kd, ka = L.handshake(pat(0x10, 32), pat(0x30, 32), pat(0x50, 32), pat(0x70, 32), pat(0x90, 32),
                                  pat(0xB0, 64), 1767226020000)
    p1 = b"secret one".ljust(496, b".")
    p2 = b"secret two".ljust(496, b"-")
    f1 = kd.out.seal(p1)
    kd.out.n = 0
    f2 = kd.out.seal(p2)
    x = bytes(a ^ b for a, b in zip(f1[:496], f2[:496]))
    print("D seals two frames with counter 0 (a sender's bug; the receiver closes at the second):")
    print("  ciphertext xor = plaintext xor:", x == bytes(a ^ b for a, b in zip(p1, p2)))
    print("  so a listener who knows one plaintext (the exchange's frames are fixed in form) reads the other,")
    print("  and with two tags under one Poly1305 key it can forge a third frame for that counter;")
    print("  it can't use it: the receiver is past counter 0. A skipped counter leaks nothing; the link closes.")
    print("M.m2_same_e_D_same_x shows the same for a D that draws e_D and x again: every frame of the second")
    print("link repeats the nonces of the first.")


# --- what a listener counts --------------------------------------------------------------------------
def golomb_bytes(positions):
    n = len(positions)
    if n == 0:
        return 0
    r = max(0, int(math.floor(math.log2(0.69 * 32768 / n))))
    bits, prev = 0, -1
    for p in sorted(positions):
        gap = p - prev - 1
        prev = p
        bits += (gap >> r) + 1 + r
    return (bits + 7) // 8


def filter():
    """ALGORITHMS s.1: the interest filter goes on every link after it is set up, Golomb-Rice coded
    (dense above 4 096 B); M6 s.7.3 fills it to a step. The coded length, in frames, is what a
    listener can count."""
    rng = random.Random(3)
    body = 491                     # an S body (M6 s.2.1); a filter's own header left out
    print("tags (a step of B7) | set positions | coded bytes | frames of 491 B")
    for n in (32, 64, 128, 256, 512, 1024, 2000):
        sizes = []
        for _ in range(20):
            pos = {rng.randrange(32768) for _ in range(4 * n)}
            b = golomb_bytes(pos)
            sizes.append(min(b, 4096) if b <= 4096 else 4096)
        b = sum(sizes) / len(sizes)
        fr = sorted({-(-s // body) for s in sizes})
        print(f"  {n:5d} | {4 * n:5d} | {b:6.0f} | {fr}")
    print("The same within the clock hour (one salt, the same tags), so the same count before and after a")
    print("quarter hour's change; the step itself lasts for days. Heard sketches, sent on request, are")
    print("Golomb or dense per bucket, up to 35 frames, and change with the half-hour buckets: a finer count.")


# --- somebody who stalls ------------------------------------------------------------------------------
def stall():
    print("s.6.1 rules 2, 5, 6 and s.3.3: 3 accepted places, 2 dials at a time, HLINK_TIMEOUT 5 s,")
    print("4 connections a minute for one address, RADIO_HOLD 60 s.")
    print("- A staller that connects and says nothing holds an accepted place 5 s: 3 places need 36")
    print("  connections a minute, from 9 or more addresses. The 4-a-minute rule doesn't hold back one")
    print("  that draws a new random address for each.")
    print("- A staller that completes the handshake and then says nothing holds the place until rule 3")
    print("  drops it: 60 s, and only when somebody waits. Its handshake costs it about the same as us.")
    print("- Fake announcements with a new D each time escape the back-off of rule 5. With m of them and")
    print("  one real neighbour, our 2 dials pick the real one after (m + 1) / 2 picks on average:")
    for m in (5, 20, 100):
        for hold in (5, 60):
            print(f"    m = {m:3d}, each fake held {hold:2d} s: about {(m + 1) / 2 * hold / 2:6.0f} s")
    print("  The real neighbour dials us as well, and gets in only if an accepted place is free.")


# --- orch's variant: no slot in D ------------------------------------------------------------
def wrongclock():
    """A device X whose clock is off by whole quarter hours (a wrong time zone set by hand: it still
    changes at everybody's moment) against a neighbour Y with a right clock; X dials Y and Y dials X.
    With the slot in D, how far each handshake gets is what a listener sees: three frames each way
    and the end after message 2 ("dial refused"), against a link."""
    sx, sy = pat(0x10, 32), pat(0x30, 32)
    now = 1767225600000 + 7 * 60 * 1000
    print("X's clock off by | slot in D: X dials Y / Y dials X | no slot: X dials Y / Y dials X")
    for off_h in (0, 0.25, 1, 3, -5, 24):
        off = int(off_h * 3600 * 1000)
        res = []
        for no_slot in (False, True):
            L.NO_SLOT = no_slot
            row = []
            for dialer_off, accept_off, sd, sa in ((off, 0, sx, sy), (0, off, sy, sx)):
                seen = L.adv_value(L.pub(sa), L.slot_of(now + accept_off))     # what the acceptor announces
                d = L.Dialer(sd, seen, pat(0x50, 32), pat(0x70, 32))
                a = L.Acceptor(sa, pat(0x90, 32), pat(0xB0, 64))
                try:
                    m3, _ = d.on_message2(a.on_message1(d.message1()), now + dialer_off)
                    a.on_message3(m3, now + accept_off)
                    row.append("link")
                except L.Refused:
                    row.append("ends after message 2")
            res.append(" / ".join(row))
        print(f"  {off_h:+6} h | {res[0]:<44} | {res[1]}")
    L.NO_SLOT = False
    print("With the slot, every handshake with X ends after message 2, in both roles and with every")
    print("neighbour, quarter hour after quarter hour: a pattern that a listener sees across X's changes.")


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else "all"
    for name, f in (("dedupe", lambda: dedupe(int(sys.argv[2]) if len(sys.argv) > 2 else 4000)), ("skew", skew),
                    ("nonce", nonce), ("filter", filter), ("stall", stall),
                    ("wrongclock", wrongclock)):
        if what in (name, "all"):
            print(f"== {name}")
            f()
