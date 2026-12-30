"""HLink, from docs/spec/M6-bluetooth.md at 51af7b8f (section 3, with 2.1, 4.1 for D and s_pub, and
5 for the change of identity), from the text alone. Nothing under crates/ or spikes/ was read.

Both ends as objects that take a message and give the next one, or refuse with the rule that the
message breaks (`Refused.rule`); time and randomness come from outside. Where the text leaves a
choice, the code says `CHOICE n`; README.md lists them with the sentence they come from.

    D = Dialer(s_D, seen, e_D, x_seed)            seen = (the 8 bytes of A's announcement)
    m1 = D.message1()                             3 frames
    A = Acceptor(s_A, e_A, eseed)
    m2 = A.on_message1(m1)                        3 frames
    m3, keys_D = D.on_message2(m2, now_ms)        1 frame; D's link is up
    keys_A = A.on_message3(m3, now_ms)            A's link is up
    f = keys_D.out.seal(plain)  /  keys_A.inn.open(f)     sealed frames, 512 B each

The primitives are those of reference/session/prims.py: X25519 (RFC 7748, with the all-zero check),
X-Wing (draft-connolly-cfrg-xwing-kem-11, M0 s.3), HKDF-SHA-256 (RFC 5869), BLAKE3,
ChaCha20-Poly1305 (RFC 8439), and the ML-KEM-768 modulus check of FIPS 203 s.7.2.
"""
from __future__ import annotations

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "session"))
import mlkem  # noqa: E402
import prims as P  # noqa: E402

VER = 0x01
FRAME = 512                      # every frame on the air (s.3.1)
PLAIN = 496                      # a sealed frame's plaintext (s.3.2: CounterAead over 496 B)
TAG = 16
LEN1, LEN2, LEN3 = 1 + 32 + 1216, 1 + 32 + 1120 + 48 + 16, 1 + 48 + 16     # 1249, 1217, 65
FRAMES1, FRAMES2, FRAMES3 = 3, 3, 1
NAME = b"hushpeer/v1/hlink/name"
CHAIN = "hushpeer/v1/hlink/chain"
SEAL = "hushpeer/v1/hlink/seal"
SPLIT = "hushpeer/v1/hlink/split"
ADV = b"hushpeer/v1/ble/adv"
SLOT_S = 900                     # NODE_KEY_ROTATION_RADIO, 15 min
HLINK_TIMEOUT_MS = 5000
# orch's variant (2026-12-31): the slot out of the announcement, D = BLAKE3-keyed(s_pub, ADV)[..8];
# s is new each quarter hour, so D is as well, and no clock enters a link. HP_HLINK_NO_SLOT=1, or
# set the module's NO_SLOT
NO_SLOT = os.environ.get("HP_HLINK_NO_SLOT") == "1"


class Refused(Exception):
    """The link closes, and nothing is said about why (s.3.3). `rule` is for tests only."""

    def __init__(self, rule):
        super().__init__(rule)
        self.rule = rule


# --- the primitives as s.3.2 names them --------------------------------------------------------
def H(*parts):
    return P.blake3(b"".join(parts))


def kdf(label, salt, ikm, info=b""):
    """hp_crypto::kdf_salted(label, salt, ikm, info), 32 B (M0 s.2.8): HKDF-SHA-256 with the salt,
    and info' = u8(len(label)) || label || info. CHOICE 1: "kdf(HLINK_CHAIN, c, X)" has info empty;
    "kdf(HLINK_SEAL, c, "", 0x01)" has ikm empty and info the one byte 01."""
    lb = label.encode("ascii")
    assert len(salt) == 32
    return P.hkdf(salt, ikm, P.u8(len(lb)) + lb + info, 32)


def seal(k, ad, p):
    """ChaCha20-Poly1305, nonce 12 zero bytes (each key once), ad = the current h."""
    return P.aead_seal(k, bytes(12), ad, p)


def unseal(k, ad, c, rule):
    try:
        return P.aead_open(k, bytes(12), ad, c)
    except P.AeadFail:
        raise Refused(rule)


def dh(k, pub, rule):
    """X25519 with the all-zero check (s.3.3)."""
    try:
        return P.x25519(k, pub)
    except P.NonContributory:
        raise Refused(rule)


def pub(k):
    return P.x25519_base(k)


def slot_of(ms):
    """slot = unix time / 900 (s.4.1), unix time in whole seconds."""
    return ms // 1000 // SLOT_S


def adv_value(s_pub, slot=None):
    """D = BLAKE3-keyed(s_pub, "hushpeer/v1/ble/adv" || u64_be(slot))[..8] (s.4.1); with NO_SLOT,
    BLAKE3-keyed(s_pub, "hushpeer/v1/ble/adv")[..8], whatever slot is given."""
    if NO_SLOT:
        return P.keyed_hash(s_pub, ADV)[:8]
    return P.keyed_hash(s_pub, ADV + P.u64(slot))[:8]


def pad(msg, frames):
    return msg + bytes(frames * FRAME - len(msg))


def unpad(data, length, frames, which):
    """CHOICE 2: the message is taken whole, as its number of frames (the transport gives frames);
    then ver, then the filling, then (message 1) the x_pub check; all before any key work."""
    if len(data) != frames * FRAME:
        raise Refused(f"{which}: not {frames} frames")
    if data[0] != VER:
        raise Refused(f"{which}: unknown ver")
    if any(data[length:]):
        raise Refused(f"{which}: filling not zero")
    return data[:length]


def xwing_pk_ok(pk):
    """M0 s.2.4: XWingPublicKey::from_bytes runs the FIPS 203 s.7.2 modulus check on pk_M; pk_X is
    any 32 bytes. CHOICE 3: a `ct` has no form to check (M0: any 1120 bytes; ML-KEM rejects
    implicitly), so only x_pub can be "not well-formed"."""
    return mlkem.ek_modulus_check(pk[:1184])


# --- after the handshake -----------------------------------------------------------------------
class FrameKey:
    """CounterAead (M0 s.2.7) over 496 B: nonce [0;4] || u64_be(counter), counter from 0, AAD empty
    (CHOICE 4, as on QUIC links, M0 s.5). The counter isn't on the air: the receiver opens with the
    next one it expects, so a frame that repeats or skips a counter doesn't open, and the link
    closes (CHOICE 5)."""

    def __init__(self, key):
        self.key, self.n = key, 0

    def nonce(self):
        return bytes(4) + P.u64(self.n)

    def seal(self, plain):
        assert len(plain) == PLAIN
        f = P.aead_seal(self.key, self.nonce(), b"", plain)
        self.n += 1
        return f

    def open(self, frame):
        if len(frame) != FRAME:
            raise Refused("frame: not 512 B")
        try:
            p = P.aead_open(self.key, self.nonce(), b"", frame)
        except P.AeadFail:
            raise Refused("frame: seal")
        self.n += 1
        return p


class Keys:
    def __init__(self, c4, h6, i_am_d, peer_s, trace):
        self.d_to_a = kdf(SPLIT, c4, b"", b"\x01" + h6)
        self.a_to_d = kdf(SPLIT, c4, b"", b"\x02" + h6)
        self.link_secret = kdf(SPLIT, c4, b"", b"\x03" + h6)
        self.out = FrameKey(self.d_to_a if i_am_d else self.a_to_d)
        self.inn = FrameKey(self.a_to_d if i_am_d else self.d_to_a)
        self.peer_s = peer_s
        trace.update(key_d_to_a=self.d_to_a, key_a_to_d=self.a_to_d, link_secret=self.link_secret)


# --- the two ends --------------------------------------------------------------------------------
H0 = H(NAME)
C0 = H0


class Dialer:
    """D. s: its radio key for the quarter hour in which it dialed (CHOICE 6: kept for the whole
    handshake, also if the quarter hour ends meanwhile). seen: the 8 bytes of the announcement that
    it answered."""

    def __init__(self, s, seen, e, x_seed, slots=(0, -1), s_pub=None):
        self.s, self.seen, self.e = s, seen, e
        self.s_pub = s_pub              # tests only: a D that sends a public key not its own
        self.x = P.XWingKey(x_seed)
        self.slots = slots           # CHOICE 7: "the current or the previous quarter hour", by D's
        self.t = {}                  # clock when message 2 has come
        self.m1 = P.u8(VER) + pub(e) + self.x.pk
        assert len(self.m1) == LEN1
        self.state = "sent1"

    def message1(self):
        return pad(self.m1, FRAMES1)

    def on_message2(self, data, now_ms):
        if self.state != "sent1":
            raise Refused("message 2 out of turn")
        self.state = "closed"        # whatever happens, a second message 2 is refused
        t = self.t
        m = unpad(data, LEN2, FRAMES2, "message 2")
        e_a, ct, sealed_s, tag2 = m[1:33], m[33:1153], m[1153:1201], m[1201:1217]
        h1 = H(H0, self.m1)
        h2 = H(h1, m[:1153])
        ee = dh(self.e, e_a, "X25519 zero: ee")
        c1 = kdf(CHAIN, C0, ee)
        ss = P.xw_decaps(self.x, ct)
        c2 = kdf(CHAIN, c1, ss)
        k1 = kdf(SEAL, c2, b"", b"\x01")
        s_a = unseal(k1, h2, sealed_s, "message 2: seal of s_A")
        sl = slot_of(now_ms)
        if NO_SLOT:
            ok = adv_value(s_a) == self.seen           # choice 7 goes
        else:
            ok = any(adv_value(s_a, sl + d) == self.seen for d in self.slots)
        if not ok:
            raise Refused("message 2: s_A doesn't give the announcement")
        h3 = H(h2, sealed_s)
        es = dh(self.e, s_a, "X25519 zero: es")
        c3 = kdf(CHAIN, c2, es)
        k2 = kdf(SEAL, c3, b"", b"\x02")
        unseal(k2, h3, tag2, "message 2: empty seal")
        h4 = H(h3, tag2)
        k3 = kdf(SEAL, c3, b"", b"\x03")
        ver = P.u8(VER)
        ad3 = H(h4, ver)                          # CHOICE 8: the ver of message 3
        sealed_d = seal(k3, ad3, self.s_pub if self.s_pub is not None else pub(self.s))
        h5 = H(h4, ver, sealed_d)                 # CHOICE 9: literally h4 || ver || sealed s_D
        se = dh(self.s, e_a, "X25519 zero: se") if self.s_pub is None else P.x25519_raw(self.s, e_a)
        c4 = kdf(CHAIN, c3, se)
        k4 = kdf(SEAL, c4, b"", b"\x04")
        tag4 = seal(k4, h5, b"")
        h6 = H(h5, tag4)
        m3 = ver + sealed_d + tag4
        assert len(m3) == LEN3
        t.update(h0=H0, h1=h1, ee=ee, c1=c1, ss=ss, c2=c2, k1=k1, h2=h2, s_A=s_a, h3=h3, es=es, c3=c3,
                 k2=k2, h4=h4, k3=k3, ad3=ad3, sealed_s_D=sealed_d, h5=h5, se=se, c4=c4, k4=k4,
                 tag4=tag4, h6=h6)
        self.state = "up"
        return pad(m3, FRAMES3), Keys(c4, h6, True, s_a, t)


class Acceptor:
    """A. s: the radio key of the identity whose announcement and listening socket took the
    connection (CHOICE 10: an identity that has ended meanwhile still answers with its own s)."""

    def __init__(self, s, e, eseed, s_pub=None):
        self.s, self.e, self.eseed = s, e, eseed
        self.s_pub = s_pub              # tests only: an A that sends a public key not its own
        self.t = {}
        self.state = "wait1"

    def on_message1(self, data):
        if self.state != "wait1":
            raise Refused("message 1 out of turn")
        self.state = "closed"
        t = self.t
        m = unpad(data, LEN1, FRAMES1, "message 1")
        e_d, x_pub = m[1:33], m[33:1249]
        if not xwing_pk_ok(x_pub):
            raise Refused("message 1: x_pub not well-formed")
        h1 = H(H0, m)
        ee = dh(self.e, e_d, "X25519 zero: ee")
        c1 = kdf(CHAIN, C0, ee)
        ct, ss = P.xw_encaps(x_pub, self.eseed)
        c2 = kdf(CHAIN, c1, ss)
        k1 = kdf(SEAL, c2, b"", b"\x01")
        head = P.u8(VER) + pub(self.e) + ct
        h2 = H(h1, head)
        sealed_s = seal(k1, h2, self.s_pub if self.s_pub is not None else pub(self.s))
        h3 = H(h2, sealed_s)
        es = dh(self.s, e_d, "X25519 zero: es") if self.s_pub is None else P.x25519_raw(self.s, e_d)
        c3 = kdf(CHAIN, c2, es)
        k2 = kdf(SEAL, c3, b"", b"\x02")
        tag2 = seal(k2, h3, b"")
        h4 = H(h3, tag2)
        m2 = head + sealed_s + tag2
        assert len(m2) == LEN2
        self.e_d, self.h4, self.c3 = e_d, h4, c3
        t.update(h0=H0, h1=h1, ee=ee, c1=c1, ct=ct, ss=ss, c2=c2, k1=k1, h2=h2, sealed_s_A=sealed_s,
                 h3=h3, es=es, c3=c3, k2=k2, tag2=tag2, h4=h4)
        self.state = "sent2"
        return pad(m2, FRAMES2)

    def on_message3(self, data, now_ms):
        if self.state != "sent2":
            raise Refused("message 3 out of turn")
        self.state = "closed"
        t = self.t
        m = unpad(data, LEN3, FRAMES3, "message 3")
        ver, sealed_d, tag4 = m[0:1], m[1:49], m[49:65]
        k3 = kdf(SEAL, self.c3, b"", b"\x03")
        ad3 = H(self.h4, ver)
        s_d = unseal(k3, ad3, sealed_d, "message 3: seal of s_D")
        h5 = H(self.h4, ver, sealed_d)
        se = dh(self.e, s_d, "X25519 zero: se")
        c4 = kdf(CHAIN, self.c3, se)
        k4 = kdf(SEAL, c4, b"", b"\x04")
        unseal(k4, h5, tag4, "message 3: empty seal")
        h6 = H(h5, tag4)
        sl = slot_of(now_ms)
        # s.3.3 "A knows what D would announce" (s.6.2); CHOICE 11: for A's slot and the one before
        self.peer_adv = (adv_value(s_d),) if NO_SLOT else (adv_value(s_d, sl), adv_value(s_d, sl - 1))
        t.update(k3=k3, ad3=ad3, s_D=s_d, h5=h5, se=se, c4=c4, k4=k4, h6=h6)
        self.state = "up"
        return Keys(c4, h6, False, s_d, t)


def handshake(s_d, s_a, e_d, x_seed, e_a, eseed, now_ms, seen=None):
    """One whole handshake; seen defaults to A's announcement for the slot of now_ms."""
    if seen is None:
        seen = adv_value(pub(s_a), slot_of(now_ms))
    d = Dialer(s_d, seen, e_d, x_seed)
    a = Acceptor(s_a, e_a, eseed)
    m1 = d.message1()
    m2 = a.on_message1(m1)
    m3, kd = d.on_message2(m2, now_ms)
    ka = a.on_message3(m3, now_ms)
    return d, a, (m1, m2, m3), kd, ka
