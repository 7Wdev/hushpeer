"""Vectors for HLink (M6-bluetooth.md s.3 at 51af7b8f, with s.4.1's D), from hlink.py.

    python hlink_vectors.py [path]      default ../transcripts/m6-hlink/m6-hlink.kat

The file says its own inputs, as the M5b and M5c ones do:
- `input <NAME>=<hex or number>`: every made-up value, once, at the top;
- `<row> in.<field>=<value>`: what a row starts from (a NAME, a number, or another row's result);
- `<row> <name>=<value>`: results, in the order they are worked out; longer than 320 B as
  `len <n> sha256 <hex>`.
X25519 keys are given as their 32 B private scalars (RFC 7748 clamps them); `x_seed` is X-Wing's
32 B secret key (draft-connolly-cfrg-xwing-kem-11 s.5.2), `eseed` its 64 B encapsulation seed.
R.<name>: one thing changed in an honest run, and the rule by which the receiving end refuses it.
N.<name>: something that one might expect to be refused and that isn't, with what comes out.
M.<name>: messages of two handshakes mixed.
"""
from __future__ import annotations

import hashlib
import os
import sys

import hlink as L
import prims as P

LINES = []
INPUTS = {}


def pat(b, n):
    return bytes((b + i) & 0xFF for i in range(n))


def put(b, at, new):
    return b[:at] + new + b[at + len(new):]


def flip(b, at, mask=0x01):
    return put(b, at, bytes([b[at] ^ mask]))


def val(v):
    if isinstance(v, (bytes, bytearray)):
        if len(v) > 320:
            return f"len {len(v)} sha256 {hashlib.sha256(v).hexdigest()}"
        return v.hex() if v else "(empty)"
    return str(v)


def inp(name, v):
    assert name not in INPUTS
    INPUTS[name] = v


def row(r, **kw):
    for k, v in kw.items():
        LINES.append(f"{r} {k}={val(v)}")


def rin(r, **kw):
    for k, v in kw.items():
        LINES.append(f"{r} in.{k}={v}")


NOW = 1767225600000 + 7 * 60 * 1000          # 2026-01-01 00:07 UTC
inp("S_D", pat(0x10, 32))
inp("S_A", pat(0x30, 32))
inp("E_D", pat(0x50, 32))
inp("X_SEED", pat(0x70, 32))
inp("E_A", pat(0x90, 32))
inp("ESEED", pat(0xB0, 64))
inp("S_OTHER", pat(0xD0, 32))
inp("E_D_2", pat(0x58, 32))
inp("X_SEED_2", pat(0x78, 32))
inp("E_A_2", pat(0x98, 32))
inp("ESEED_2", pat(0xC0, 64))
inp("NOW_MS", NOW)
I = INPUTS
SLOT = L.slot_of(NOW)


def honest(e_d=None, x=None, e_a=None, es=None, now=NOW, seen=None, s_d=None, s_a=None):
    return L.handshake(s_d or I["S_D"], s_a or I["S_A"], e_d or I["E_D"], x or I["X_SEED"],
                       e_a or I["E_A"], es or I["ESEED"], now, seen)


def whole(name, e_d, x, e_a, es, now, seen_slot, note):
    s_pub_a = L.pub(I["S_A"])
    seen = L.adv_value(s_pub_a, L.slot_of(now) + seen_slot)
    d, a, (m1, m2, m3), kd, ka = honest(I[e_d], I[x], I[e_a], I[es], now, seen)
    r = name
    rin(r, s_D="S_D", s_A="S_A", e_D=e_d, x_seed=x, e_A=e_a, eseed=es, now_ms=now, note=note)
    sl = L.slot_of(now)
    if L.NO_SLOT:
        row(r, s_D_pub=L.pub(I["S_D"]), s_A_pub=s_pub_a, adv_A=L.adv_value(s_pub_a), seen=seen,
            e_D_pub=L.pub(I[e_d]), x_pub=d.x.pk, e_A_pub=L.pub(I[e_a]))
    else:
        row(r, slot=sl, s_D_pub=L.pub(I["S_D"]), s_A_pub=s_pub_a, adv_A_slot=L.adv_value(s_pub_a, sl),
            adv_A_previous=L.adv_value(s_pub_a, sl - 1), seen=seen, e_D_pub=L.pub(I[e_d]), x_pub=d.x.pk,
            e_A_pub=L.pub(I[e_a]))
    row(r, message1=m1, message1_head=m1[:L.LEN1])
    ta, td = a.t, d.t
    row(r, h0=ta["h0"], h1=ta["h1"], ee=ta["ee"], c1=ta["c1"], ct=ta["ct"], ss=ta["ss"], c2=ta["c2"],
        k1=ta["k1"], h2=ta["h2"], sealed_s_A=ta["sealed_s_A"], h3=ta["h3"], es=ta["es"], c3=ta["c3"],
        k2=ta["k2"], tag2=ta["tag2"], h4=ta["h4"])
    row(r, message2=m2)
    row(r, k3=td["k3"], ad3=td["ad3"], sealed_s_D=td["sealed_s_D"], h5=td["h5"], se=td["se"], c4=td["c4"],
        k4=td["k4"], tag4=td["tag4"], h6=td["h6"])
    row(r, message3=m3, message3_head=m3[:L.LEN3])
    assert ka.link_secret == kd.link_secret and td["h6"] == ta["h6"]
    if L.NO_SLOT:
        row(r, key_d_to_a=kd.d_to_a, key_a_to_d=kd.a_to_d, link_secret=kd.link_secret, adv_D=a.peer_adv[0])
    else:
        row(r, key_d_to_a=kd.d_to_a, key_a_to_d=kd.a_to_d, link_secret=kd.link_secret,
            adv_D_slot=a.peer_adv[0], adv_D_previous=a.peer_adv[1])
    # frames: two each way; plaintext i = pat(i, 496)
    for i, (snd, rcv, way) in enumerate(((kd.out, ka.inn, "d_to_a"), (kd.out, ka.inn, "d_to_a"),
                                         (ka.out, kd.inn, "a_to_d"), (ka.out, kd.inn, "a_to_d"))):
        n = snd.n
        plain = pat(i, L.PLAIN)
        f = snd.seal(plain)
        assert rcv.open(f) == plain
        row(r, **{f"frame_{way}_{n}_plain": f"pat({i}, 496)", f"frame_{way}_{n}": f,
                  f"frame_{way}_{n}_tag": f[-16:]})
    return d, a, (m1, m2, m3), kd, ka


def refuse(name, change, rule_expected, run):
    try:
        run()
    except L.Refused as e:
        assert e.rule == rule_expected, (name, e.rule, rule_expected)
        rin(name, change=change)
        row(name, refused=e.rule)
        return
    raise AssertionError(f"{name} was not refused")


def at_a(m1):
    def run():
        L.Acceptor(I["S_A"], I["E_A"], I["ESEED"]).on_message1(m1)
    return run


def at_d(m2, seen=None, now=NOW, slots=(0, -1)):
    def run():
        d = L.Dialer(I["S_D"], seen or L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED"], slots)
        d.on_message2(m2, now)
    return run


def at_a3(m3, a_factory=None):
    def run():
        d = L.Dialer(I["S_D"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED"])
        a = L.Acceptor(I["S_A"], I["E_A"], I["ESEED"])
        a.on_message1(d.message1())
        a.on_message3(m3, NOW)
    return run


def refusals(m1, m2, m3):
    # message 1, at A
    refuse("R.1.ver_0", "message 1, ver = 00", "message 1: unknown ver", at_a(put(m1, 0, b"\x00")))
    refuse("R.1.ver_2", "message 1, ver = 02", "message 1: unknown ver", at_a(put(m1, 0, b"\x02")))
    refuse("R.1.two_frames", "message 1 as 2 frames (its first 1 024 B)", "message 1: not 3 frames",
           at_a(m1[:1024]))
    refuse("R.1.four_frames", "message 1 and one frame of zeros more", "message 1: not 3 frames",
           at_a(m1 + bytes(512)))
    refuse("R.1.filling_first", "message 1, byte 1 249 (the first of the filling) = 01",
           "message 1: filling not zero", at_a(flip(m1, L.LEN1)))
    refuse("R.1.filling_last", "message 1, byte 1 535 = 80", "message 1: filling not zero",
           at_a(flip(m1, 1535, 0x80)))
    # the first coefficient of pk_M's t-hat = q = 3329 = 0xd01: bytes 33, 34 low nibble
    bad = bytearray(m1)
    bad[33] = 0x01
    bad[34] = (bad[34] & 0xF0) | 0x0D
    refuse("R.1.x_pub_coefficient_q", "message 1, x_pub's first 12-bit coefficient of t-hat = 3329 (q)",
           "message 1: x_pub not well-formed", at_a(bytes(bad)))
    refuse("R.1.e_D_zero", "message 1, e_D = 32 zero bytes", "X25519 zero: ee", at_a(put(m1, 1, bytes(32))))
    refuse("R.1.e_D_order_4", "message 1, e_D = 01 then 31 zero bytes (u = 1)", "X25519 zero: ee",
           at_a(put(m1, 1, b"\x01" + bytes(31))))
    # message 2, at D
    refuse("R.2.ver_0", "message 2, ver = 00", "message 2: unknown ver", at_d(put(m2, 0, b"\x00")))
    refuse("R.2.filling", "message 2, byte 1 217 = 01", "message 2: filling not zero", at_d(flip(m2, L.LEN2)))
    refuse("R.2.two_frames", "message 2 as 2 frames", "message 2: not 3 frames", at_d(m2[:1024]))
    refuse("R.2.e_A_zero", "message 2, e_A = 32 zero bytes", "X25519 zero: ee", at_d(put(m2, 1, bytes(32))))
    refuse("R.2.e_A_byte", "message 2, e_A[0] ^= 01", "message 2: seal of s_A", at_d(flip(m2, 1)))
    refuse("R.2.ct_first", "message 2, ct[0] ^= 01", "message 2: seal of s_A", at_d(flip(m2, 33)))
    refuse("R.2.ct_last", "message 2, ct[1119] ^= 01 (in X-Wing's ct_X)", "message 2: seal of s_A",
           at_d(flip(m2, 1152)))
    refuse("R.2.sealed_s_A", "message 2, sealed s_A[0] ^= 01", "message 2: seal of s_A", at_d(flip(m2, 1153)))
    refuse("R.2.sealed_s_A_tag", "message 2, sealed s_A[47] ^= 01", "message 2: seal of s_A", at_d(flip(m2, 1200)))
    refuse("R.2.tag2", "message 2, the empty seal's tag[0] ^= 01", "message 2: empty seal", at_d(flip(m2, 1201)))
    # an A with another key, honest otherwise
    a2 = L.Acceptor(I["S_OTHER"], I["E_A"], I["ESEED"])
    m2o = a2.on_message1(m1)
    refuse("R.2.other_s_A", "A answers with S_OTHER, the announcement is S_A's", "message 2: s_A doesn't give the announcement",
           at_d(m2o))
    if L.NO_SLOT:
        for name, dt, what in (("N.D_clock_3h_ahead", 3 * 3600 * 1000, "D's clock 3 h ahead of A's"),
                               ("N.D_clock_1d_behind", -86400 * 1000, "D's clock a day behind A's")):
            m3x, _ = L.Dialer(I["S_D"], L.adv_value(L.pub(I["S_A"])), I["E_D"], I["X_SEED"]).on_message2(m2, NOW + dt)
            rin(name, change=what + " (no slot in D: no clock enters the link)")
            row(name, message3=m3x, accepted="yes, by D")
    else:
        refuse("R.2.seen_two_slots_ago", "D saw S_A's announcement for slot - 2", "message 2: s_A doesn't give the announcement",
               at_d(m2, seen=L.adv_value(L.pub(I["S_A"]), SLOT - 2)))
        refuse("R.2.A_clock_ahead", "S_A's announcement for slot + 1 (A's clock a quarter hour ahead; CHOICE 7)",
               "message 2: s_A doesn't give the announcement", at_d(m2, seen=L.adv_value(L.pub(I["S_A"]), SLOT + 1)))
    # a liar A with s_A = 32 zero bytes, and an announcement made from that
    a3 = L.Acceptor(I["S_OTHER"], I["E_A"], I["ESEED"], s_pub=bytes(32))
    refuse("R.2.s_A_zero", "A seals s_A = 32 zero bytes and announced from it", "X25519 zero: es",
           at_d(a3.on_message1(m1), seen=L.adv_value(bytes(32), SLOT)))
    # somebody in the middle who learned s_A_pub by dialing A, with its own private key
    a4 = L.Acceptor(I["S_OTHER"], I["E_A"], I["ESEED"], s_pub=L.pub(I["S_A"]))
    refuse("R.2.posed_s_A", "an A that seals S_A's public key but has S_OTHER's private key",
           "message 2: empty seal", at_d(a4.on_message1(m1)))
    # message 3, at A
    refuse("R.3.ver_0", "message 3, ver = 00", "message 3: unknown ver", at_a3(put(m3, 0, b"\x00")))
    refuse("R.3.filling", "message 3, byte 65 = 01", "message 3: filling not zero", at_a3(flip(m3, L.LEN3)))
    refuse("R.3.sealed_s_D", "message 3, sealed s_D[0] ^= 01", "message 3: seal of s_D", at_a3(flip(m3, 1)))
    refuse("R.3.tag4", "message 3, the empty seal's tag[0] ^= 01", "message 3: empty seal", at_a3(flip(m3, 49)))
    d5 = L.Dialer(I["S_OTHER"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED"], s_pub=bytes(32))
    a5 = L.Acceptor(I["S_A"], I["E_A"], I["ESEED"])
    m3z, _ = d5.on_message2(a5.on_message1(d5.message1()), NOW)
    refuse("R.3.s_D_zero", "D seals s_D = 32 zero bytes", "X25519 zero: se", lambda: a5.on_message3(m3z, NOW))
    d6 = L.Dialer(I["S_OTHER"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED"], s_pub=L.pub(I["S_D"]))
    a6 = L.Acceptor(I["S_A"], I["E_A"], I["ESEED"])
    m3p, _ = d6.on_message2(a6.on_message1(d6.message1()), NOW)
    refuse("R.3.posed_s_D", "a D that seals S_D's public key but has S_OTHER's private key", "message 3: empty seal",
           lambda: a6.on_message3(m3p, NOW))


def oddities(m1):
    # x_pub with pk_X = 32 zero bytes: well-formed by M0 (X-Wing has no check); the link comes up
    m1z = put(m1, 1 + 32 + 1184, bytes(32))
    a = L.Acceptor(I["S_A"], I["E_A"], I["ESEED"])
    m2 = a.on_message1(m1z)
    rin("N.x_pub_X_zero", change="message 1 with x_pub's pk_X = 32 zero bytes, sent so by D itself",
        note="X-Wing's X25519 half gives 32 zero bytes, which M0 allows; ee and ML-KEM still hold")
    row("N.x_pub_X_zero", h1=a.t["h1"], ss=a.t["ss"], message2=m2, accepted="yes, by A")
    # e_D's top bit set: X25519 masks it (RFC 7748), so A works out the same ee; but its h1 is
    # over the bytes it got, so D, whose h1 is over its own, can't open message 2
    m1t = flip(m1, 32, 0x80)
    a = L.Acceptor(I["S_A"], I["E_A"], I["ESEED"])
    m2t = a.on_message1(m1t)
    rin("N.e_D_top_bit", change="message 1 with e_D[31] ^= 80 in transit",
        note="A takes it, with the same ee as the honest run")
    row("N.e_D_top_bit", ee_as_honest=int(a.t["ee"] == P.x25519(I["E_A"], L.pub(I["E_D"]))))
    refuse("R.2.after_e_D_top_bit", "D gets A's answer to N.e_D_top_bit", "message 2: seal of s_A", at_d(m2t))


def mixed():
    _, a1, (m1, m2, m3), kd1, ka1 = honest()
    # the same e_D and x: message 1 is the same, so message 2 of the first fits the second
    d = L.Dialer(I["S_D"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED"])
    m3b, kd2 = d.on_message2(m2, NOW)
    rin("M.m2_same_e_D_same_x", change="D's second handshake with E_D and X_SEED again; message 2 of the first",
        note="accepted: the same keys as the first, so D's frames repeat its nonces (keystream and Poly1305 key)")
    row("M.m2_same_e_D_same_x", accepted="yes", same_link_secret=int(kd2.link_secret == kd1.link_secret),
        same_message3=int(m3b == m3))
    d = L.Dialer(I["S_D"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED_2"])
    refuse("M.m2_same_e_D_other_x", "D's second handshake with E_D again and X_SEED_2; message 2 of the first",
           "message 2: seal of s_A", lambda: d.on_message2(m2, NOW))
    d = L.Dialer(I["S_D"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D_2"], I["X_SEED"])
    refuse("M.m2_other_e_D_same_x", "D's second handshake with E_D_2 and X_SEED; message 2 of the first",
           "message 2: seal of s_A", lambda: d.on_message2(m2, NOW))
    a = L.Acceptor(I["S_A"], I["E_A_2"], I["ESEED_2"])
    a.on_message1(m1)
    refuse("M.m3_replayed", "message 1 again (replayed), A answers with E_A_2 and ESEED_2; then message 3 of the first",
           "message 3: seal of s_D", lambda: a.on_message3(m3, NOW))
    a = L.Acceptor(I["S_OTHER"], I["E_A_2"], I["ESEED_2"])
    m2x = a.on_message1(m1)
    refuse("M.m1_to_another_A", "D's message 1 handed to a device with S_OTHER, its message 2 back to D",
           "message 2: s_A doesn't give the announcement", at_d(m2x))
    d = L.Dialer(I["S_D"], L.adv_value(L.pub(I["S_A"]), SLOT), I["E_D"], I["X_SEED"])
    d.on_message2(m2, NOW)
    refuse("M.m2_twice", "message 2 again on a link that is up", "message 2 out of turn",
           lambda: d.on_message2(m2, NOW))
    refuse("M.m3_twice", "message 3 again on a link that is up", "message 3 out of turn",
           lambda: a1.on_message3(m3, NOW))
    # frames: a sender that repeats a counter, skips one, or two frames swapped
    _, _, _, kd, ka = honest()
    f0 = kd.out.seal(pat(0, 496))
    ka.inn.open(f0)
    kd.out.n = 0
    f1 = kd.out.seal(pat(1, 496))
    refuse("M.frame_counter_repeated", "D seals its second frame with counter 0 again", "frame: seal",
           lambda: ka.inn.open(f1))
    _, _, _, kd, ka = honest()
    ka.inn.open(kd.out.seal(pat(0, 496)))
    kd.out.n = 2
    f2 = kd.out.seal(pat(2, 496))
    refuse("M.frame_counter_skipped", "D seals its second frame with counter 2", "frame: seal",
           lambda: ka.inn.open(f2))
    _, _, _, kd, ka = honest()
    g0, g1 = kd.out.seal(pat(0, 496)), kd.out.seal(pat(1, 496))
    refuse("M.frames_swapped", "D's frames 0 and 1 arrive as 1, 0", "frame: seal", lambda: ka.inn.open(g1))


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..",
                                                               "transcripts", "m6-hlink",
                                                               "m6-hlink-noslot.kat" if L.NO_SLOT else "m6-hlink.kat")
    _, _, (m1, m2, m3), _, _ = whole("H.1", "E_D", "X_SEED", "E_A", "ESEED", NOW, 0, "the announcement of this slot")
    whole("H.2", "E_D_2", "X_SEED_2", "E_A_2", "ESEED_2", NOW + 8 * 60 * 1000, -1,
          "D dials 8 min later, in the next quarter hour by its clock" if L.NO_SLOT else
          "D saw the announcement in the slot before (NOW_MS + 8 min is the next slot)")
    refusals(m1, m2, m3)
    oddities(m1)
    mixed()
    head = [
        "# HLink, M6-bluetooth.md s.3 at 51af7b8f (s.4.1 for D), from the text alone. Vectors with their inputs. Reference implementor.",
        "# H = BLAKE3; kdf(label, salt, ikm, info) = HKDF-SHA-256(salt, ikm, u8(len label) || label || info), 32 B; labels",
        "# hushpeer/v1/hlink/{chain, seal, split}; kdf(CHAIN, c, X) has info empty; kdf(SEAL, c, \"\", 0x0n) has ikm empty.",
        "# seal = ChaCha20-Poly1305, nonce 12 zero bytes; frames: nonce 4 zero bytes || u64_be(counter), AAD empty.",
        "# h1 is over message 1 without its filling (1 249 B); h2 over message 2's first 1 153 B.",
        "# A value longer than 320 B is given as 'len <n> sha256 <hex>'.",
    ]
    if L.NO_SLOT:
        head[0:1] = ["# HLink, M6-bluetooth.md s.3 at 51af7b8f, with orch's variant of 2026-12-31: D = BLAKE3-keyed(s_pub, \"hushpeer/v1/ble/adv\")[..8],",
                     "# no slot (s.4.1 otherwise). Vectors with their inputs. Reference implementor."]
    text = "\n".join(head + [f"input {k}={val(v)}" for k, v in INPUTS.items()] + LINES) + "\n"
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="ascii", newline="\n") as f:
        f.write(text)
    print(f"{len(LINES)} lines -> {path}")


if __name__ == "__main__":
    main()
