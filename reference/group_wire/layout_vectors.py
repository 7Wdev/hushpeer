"""Vectors for docs/spec/M5b-layouts.md §1 to §6, fourth draft (5c7961ff: the third, 92972563, with
op_hash naming op_key_hash and, in a Devices with flag bit 0, join_key_hash; and SetRole =
account ‖ role ‖ keys, for role 1 also ‖ cutoffs, keys there may be empty), from the text alone:
one for each row, with the readings where the text leaves a choice (L-n, in
docs/reports/M5b-layouts-reference.md). M5b-2's CreateLink, RevokeLink and OpenDoor are left out.

    python layout_vectors.py [results_path]

The file says its own inputs, so that it can be compared without this code:
- `input <NAME>=<value>`: every made-up value, once, at the top;
- `<row> in.<field>=<value>`: a row's fields, in the order of the layout, each a NAME from the
  table, a number, or hex;
- `<row> <name>=<value>`: the results. A value longer than 320 B is given by its length and SHA-256.
"""
from __future__ import annotations

import hashlib
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "session"))
import blake3 as _b3  # noqa: E402
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: E402
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat  # noqa: E402

import cover_vectors  # noqa: E402
import m5a_crypto  # noqa: E402
import mldsa  # noqa: E402

LBL = "hushpeer/v1/group/"
MANIFEST_OBJECT = "hushpeer/v1/identity/manifest-object"     # M5a §7.4, for object_tag(i)
BACKUP_PIECE_DATA_MAX = 7197                                  # M5a §7.4


def label(name):
    return LBL + name


def DERIVE(name, data, n):
    return _b3.blake3(data, derive_key_context=label(name)).digest(length=n)


def KEYED(key, data, n=32):
    return _b3.blake3(data, key=key).digest(length=n)


def BLAKE3(data, n=32):
    return _b3.blake3(data).digest(length=n)


def pat(b, n):
    return bytes((b + i) % 256 for i in range(n))


def u8(x):
    return bytes([x])


def u16(x):
    return x.to_bytes(2, "big")


def u32(x):
    return x.to_bytes(4, "big")


def u64(x):
    return x.to_bytes(8, "big")


lines = []
INPUTS = []


def fmt(v):
    if isinstance(v, (bytes, bytearray)):
        return v.hex() if len(v) <= 320 else f"len {len(v)} sha256 {hashlib.sha256(v).hexdigest()}"
    return str(v)


def I(name, value):
    """A made-up input, named; listed at the top of the file."""
    INPUTS.append(f"input {name}={value.hex() if isinstance(value, bytes) else value}")
    return value


def out(row, name, value):
    lines.append(f"{row} {name}={fmt(value)}")


def inp(row, **fields):
    for k, v in fields.items():
        lines.append(f"{row} in.{k}={v if isinstance(v, str) else fmt(v)}")


# --- inputs ---------------------------------------------------------------------------------
GROUP_SECRET = I("GROUP_SECRET", pat(0x10, 32))
GROUP_SECRET_2 = I("GROUP_SECRET_2", pat(0x30, 32))
DOOR_KEY = I("DOOR_KEY", pat(0x50, 32))
DOOR_KEY_2 = I("DOOR_KEY_2", pat(0x60, 32))
GROUP_ID = I("GROUP_ID", pat(0x70, 32))
ACCOUNT_V = I("ACCOUNT_V", pat(0x90, 32))
ACCOUNT_N = I("ACCOUNT_N", pat(0xB0, 32))
DEVICE = I("DEVICE", pat(0xD0, 16))
DEVICE_2 = I("DEVICE_2", pat(0xE0, 16))
EPOCH = I("EPOCH", 20817)
AT_MS = I("AT_MS", 1767139200000)
OBJREF = I("OBJREF", pat(0x01, 32) + pat(0x21, 32) + u8(1))
ANCHOR = I("ANCHOR", pat(0x41, 16) + u16(4433) + pat(0x61, 32))
SALT = I("SALT", pat(0xF0, 8))
STATE_TAG = I("STATE_TAG", pat(0x05, 8))
OP_SEED = I("OP_SEED", pat(0x80, 64))          # ed_seed ‖ ξ of the operation key
OP_SEED_2 = I("OP_SEED_2", pat(0xC0, 64))
JOIN_SEED = I("JOIN_SEED", pat(0xA0, 32))
CK = I("CK", pat(0x11, 32))
HINT_KEY = I("HINT_KEY", pat(0x22, 32))
SIGN_SEED = I("SIGN_SEED", pat(0x33, 32))
ACK_ROOT = I("ACK_ROOT", pat(0x44, 32))
SLOT4 = I("SLOT4", pat(0x5A, 8))
ENV16 = I("ENV16", u8(0x16) + pat(0x3C, 399))
TAGS7_REST = I("TAGS7_REST", pat(0x6B, 32))
H_A = I("H_A", pat(0x12, 32))                  # an op_hash
H_B = I("H_B", pat(0x32, 32))
H_OFFER = I("H_OFFER", pat(0x15, 32))
H_ROTATE = I("H_ROTATE", pat(0x13, 32))
PARENT_1 = I("PARENT_1", pat(0x01, 32))
PARENT_2 = I("PARENT_2", pat(0x02, 32))
HEAD_1 = I("HEAD_1", pat(0x21, 32))
HEAD_2 = I("HEAD_2", pat(0x31, 32))
MID_1 = I("MID_1", pat(0x01, 8))               # message_ids
MID_2 = I("MID_2", pat(0x09, 8))
LOG_X = I("LOG_X", pat(0x03, 8))
STATE_X = I("STATE_X", pat(0x0B, 8))
HELLO_OKH = I("HELLO_OKH", pat(0x77, 32))
HELLO_ACK = I("HELLO_ACK", pat(0x88, 32))
SK_PUB = I("SK_PUB", pat(0x66, 32))
MBOX_K = I("MBOX_K", pat(0x99, 32))
INBOX_K = I("INBOX_K", pat(0xAA, 32))
NONCE_C = I("NONCE_C", pat(0xC0, 16))           # Create's nonce
NONCE_C2 = I("NONCE_C2", pat(0xC1, 16))
MAN_H = I("MAN_H", pat(0x14, 32))               # manifest hashes
MAN_H2 = I("MAN_H2", pat(0x17, 32))
MAN_H3 = I("MAN_H3", pat(0x18, 32))
CONTENT = I("CONTENT", b"\x01" + b"hello group")
LONG = I("LONG", b"\x01" + pat(0x20, 300))
OBJECT_KEY = I("OBJECT_KEY", pat(0x19, 32))
NONCE_O1 = I("NONCE_O1", pat(0x1A, 24))
NONCE_O3 = I("NONCE_O3", pat(0x1B, 24))
NONCE_O6 = I("NONCE_O6", pat(0x1C, 24))
NONCE_O2 = I("NONCE_O2", pat(0x1D, 24))
NONCE_O7 = I("NONCE_O7", pat(0x1E, 24))
NONCE_DOOR = I("NONCE_DOOR", pat(0x1F, 24))
E_X = I("E_X", pat(0x1D, 16))


def anchors(k):
    return u8(k) + ANCHOR * k


# --- signatures and key pairs (M0 §2.5, §4.1; layouts' conventions) --------------------------
class Hybrid:
    def __init__(self, seed64):
        assert len(seed64) == 64
        self.ed = Ed25519PrivateKey.from_private_bytes(seed64[:32])
        ed_pk = self.ed.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
        self.ml_pk, self.ml_sk = mldsa.keygen_internal(seed64[32:])
        self.vk = ed_pk + self.ml_pk
        assert len(self.vk) == 1984

    def sign(self, lbl, msg, rnd=bytes(32)):
        """M0 sign(label, msg): M' = u8(len(label)) ‖ label ‖ vk ‖ msg, ML-DSA ctx = label; the
        hedge's rnd is fixed to zeros for vectors."""
        lb = lbl.encode()
        m = u8(len(lb)) + lb + self.vk + msg
        sig = self.ed.sign(m) + mldsa.sign(self.ml_sk, m, lb, rnd)
        assert len(sig) == 3373
        return sig


def ed_sign(seed32, lbl, msg):
    """Ed25519 alone, as the conventions say: over u8(len(label)) ‖ label ‖ sign_pub ‖ msg."""
    sk = Ed25519PrivateKey.from_private_bytes(seed32)
    pub = sk.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    lb = lbl.encode()
    return pub, sk.sign(u8(len(lb)) + lb + pub + msg)


def join_pair(seed32):
    """A pair from a seed: DERIVE(its label, seed, 64) as M0's ed_seed ‖ ξ; the label join-key."""
    return Hybrid(DERIVE("join-key", seed32, 64))


OP_KEY = Hybrid(OP_SEED)
OP_KEY_2 = Hybrid(OP_SEED_2)


# --- §1 keys and tags, and the cover -------------------------------------------------------
def keys_and_tags():
    secret_id = DERIVE("secret-id", GROUP_SECRET, 4)
    inp("1.secret_id", group_secret="GROUP_SECRET")
    out("1.secret_id", "value", secret_id)
    inp("1.group_ref", group_id="GROUP_ID")
    out("1.group_ref", "value", GROUP_ID[:8])
    ik = DERIVE("inbox", GROUP_SECRET + ACCOUNT_N, 32)
    inp("1.inbox_key", group_secret="GROUP_SECRET", account_id="ACCOUNT_N")
    out("1.inbox_key", "value", ik)
    mbox = [DERIVE("mbox", ik + u8(i), 32) for i in range(3)]
    for i in range(3):
        inp(f"1.mbox_key{i}", inbox_key="1.inbox_key", i=i)
        out(f"1.mbox_key{i}", "value", mbox[i])
    subs = [DERIVE("door", DOOR_KEY + u8(s), 32) for s in range(3)]
    for s in range(3):
        inp(f"1.door_sub{s}", door_key="DOOR_KEY", s=s)
        out(f"1.door_sub{s}", "value", subs[s])
    dtag = KEYED(ik, b"gdev" + DEVICE + u64(EPOCH))[:8]
    inp("1.device_tag", inbox_key="1.inbox_key", device_id="DEVICE", epoch="EPOCH")
    out("1.device_tag", "value", dtag)
    mtags = [KEYED(mbox[i], b"gmbx" + u64(EPOCH))[:8] for i in range(3)]
    inp("1.mailbox_tag", mbox_key="1.mbox_key0", epoch="EPOCH")
    out("1.mailbox_tag", "value", mtags[0])
    door_tag = KEYED(subs[0], b"gdor" + u64(EPOCH))[:8]
    inp("1.door_tag", door_sub="1.door_sub0", epoch="EPOCH")
    out("1.door_tag", "value", door_tag)
    a, b = sorted([GROUP_SECRET, GROUP_SECRET_2])
    inp("1.merged_secret", secrets="GROUP_SECRET GROUP_SECRET_2")
    out("1.merged_secret", "value", DERIVE("merge", a + b, 32))
    return secret_id, ik, dtag, mtags, subs, door_tag


def covers(ik, dtag, mtags, subs, door_tag, env17):
    """The cover's two new rows (M1b §6.7): kind 6 with inbox_key and the receiver's device_id,
    kind 7 with door_sub(s) and ctx zero."""
    tags = dtag + b"".join(mtags) + SLOT4
    k, s, payload = cover_vectors.cover(6, ik, DEVICE, EPOCH, tags, env17)
    inp("1.cover6", kind=6, secret="1.inbox_key", ctx="DEVICE", epoch="EPOCH",
        tags="1.device_tag ‖ the 3 mailbox tags of mbox_key0..2 ‖ SLOT4", envelope="2.2.envelope")
    out("1.cover6", "tags", tags)
    out("1.cover6", "keys", k)
    out("1.cover6", "s", s)
    out("1.cover6", "payload", payload)
    tags7 = door_tag + TAGS7_REST
    k, s, payload = cover_vectors.cover(7, subs[0], bytes(16), EPOCH, tags7, ENV16)
    inp("1.cover7", kind=7, secret="1.door_sub0", ctx="16 zero bytes", epoch="EPOCH",
        tags="1.door_tag ‖ TAGS7_REST", envelope="ENV16")
    out("1.cover7", "tags", tags7)
    out("1.cover7", "keys", k)
    out("1.cover7", "s", s)
    out("1.cover7", "payload", payload)


# --- §2.1 GroupPart, message_id, dtype 0x06 --------------------------------------------------
def group_part(seq, part, parts, secret_id, data):
    return u64(seq) + u8(part) + u8(parts) + STATE_TAG + secret_id + data


def messages(secret_id):
    gp = group_part(7, 0, 1, secret_id, CONTENT)
    inp("2.1.GroupPart", seq=7, part=0, parts=1, state_tag="STATE_TAG", secret_id="1.secret_id", data="CONTENT")
    out("2.1.GroupPart", "bytes", gp)
    inp("2.1.message_id", group_id="GROUP_ID", account_id="ACCOUNT_N", device_id="DEVICE", content="CONTENT")
    out("2.1.message_id", "value", DERIVE("message-id", GROUP_ID + ACCOUNT_N + DEVICE + CONTENT, 8))
    inp("2.1.dtype06", flags="00", group_ref="1.group_ref", part="2.1.GroupPart")
    out("2.1.dtype06", "bytes", u8(0x06) + u8(0x00) + GROUP_ID[:8] + gp)
    inp("2.1.dtype06_resend", flags="02", orig_device="DEVICE_2", group_ref="1.group_ref", part="2.1.GroupPart")
    out("2.1.dtype06_resend", "bytes", u8(0x06) + u8(0x02) + DEVICE_2 + GROUP_ID[:8] + gp)
    p0 = group_part(8, 0, 2, secret_id, LONG[:217])
    p1 = group_part(8, 1, 2, secret_id, LONG[217:])
    inp("2.1.dtype06_part0of2", flags="00", seq=8, part=0, parts=2, data="LONG[0..217]")
    out("2.1.dtype06_part0of2", "bytes", u8(0x06) + u8(0x00) + GROUP_ID[:8] + p0)
    inp("2.1.dtype06_part1of2", flags="00", seq=8, part=1, parts=2, data="LONG[217..]")
    out("2.1.dtype06_part1of2", "bytes", u8(0x06) + u8(0x00) + GROUP_ID[:8] + p1)
    return gp


# --- §2.2 envelope 0x17 ---------------------------------------------------------------------
def envelope(gp):
    gen, n = 3, 5
    inp("2.2", ck_n="CK", hint_key="HINT_KEY", sign_seed="SIGN_SEED (Ed25519)", gen=gen, n=n,
        account_id="ACCOUNT_N", device_id="DEVICE", part="2.1.GroupPart", arc="from 100, to 40000")
    mk_nonce = DERIVE("message", CK, 56)
    mk, nonce = mk_nonce[:32], mk_nonce[32:]
    out("2.2.mk", "value", mk)
    out("2.2.nonce", "value", nonce)
    out("2.2.ck_next", "value", DERIVE("chain", CK, 32))
    hint = DERIVE("hint", HINT_KEY + u32(n), 8)
    out("2.2.hint", "value", hint)
    ad = u8(0x17) + hint + GROUP_ID + ACCOUNT_N + DEVICE + u32(gen) + u32(n)
    out("2.2.ad", "value", ad)
    rest = u16(len(gp)) + gp
    rest += bytes(371 - 64 - len(rest))
    pub, sig = ed_sign(SIGN_SEED, label("message-sig"), ad + rest)
    out("2.2.sign_pub", "value", pub)
    out("2.2.signature", "value", sig)
    plain = sig + rest
    assert len(plain) == 371
    ct = m5a_crypto.xchacha_seal(mk, nonce, ad, plain)
    env = u8(0x17) + u16(100) + u16(40000) + hint + ct
    assert len(env) == 400
    out("2.2.envelope", "bytes", env)
    E = BLAKE3(u8(0x17) + env[5:400])[:16]
    out("2.2.E", "value", E)
    out("2.2.ring_place", "value", int.from_bytes(BLAKE3(E + ACCOUNT_N + DEVICE)[:2], "big"))
    ack_key = DERIVE("ack", ACK_ROOT + GROUP_ID + ACCOUNT_V + DEVICE_2, 32)
    inp("2.2.ack_key", ack_root="ACK_ROOT", group_id="GROUP_ID", account_id="ACCOUNT_V", device_id="DEVICE_2")
    out("2.2.ack_key", "value", ack_key)
    out("2.2.ack_secret", "value", KEYED(ack_key, E)[:16])
    return env


# --- §3 control objects ---------------------------------------------------------------------
def control(secret_id):
    def row(name, payload, **f):
        inp(f"3.{name}", **f)
        out(f"3.{name}", "payload", payload)
    row("OpNotice", H_A + OBJREF + anchors(2), op_hash="H_A", object_ref="OBJREF", anchors="2 × ANCHOR")
    row("SenderKey", u32(3) + u32(5) + CK + HINT_KEY + SK_PUB + u64(9),
        gen=3, n=5, ck_n="CK", hint_key="HINT_KEY", sign_pub="SK_PUB", next_seq=9)
    row("Hello", HELLO_OKH + HELLO_ACK + u64(4) + secret_id + u8(0x01),
        op_key_hash="HELLO_OKH", ack_key="HELLO_ACK", manifest_version=4, secret_id="1.secret_id", flags="01")
    row("Ask_secret", u8(1) + u8(0), what=1, count=0)
    row("Ask_messages", u8(2) + u8(2) + MID_1 + MID_2, what=2, count=2, ids="MID_1 MID_2")
    row("Ask_ops", u8(3) + u8(1) + H_A, what=3, count=1, ids="H_A")
    row("Ask_keys", u8(4) + u8(2) + H_A + H_B, what=4, count=2, ids="H_A H_B")
    row("Ask_welcome", u8(5) + u8(0), what=5, count=0)
    row("Heads", LOG_X + STATE_X + u8(2) + u8(1) + H_A + u8(1) + MID_1,
        log="LOG_X", state="STATE_X", unknown=2, n=1, op_hashes="H_A", m=1, message_ids="MID_1")
    row("Secret", GROUP_SECRET + DOOR_KEY + H_ROTATE, group_secret="GROUP_SECRET", door_key="DOOR_KEY",
        op_hash="H_ROTATE")
    row("Welcome", GROUP_ID + OBJREF + anchors(1), group_id="GROUP_ID", object_ref="OBJREF", anchors="1 × ANCHOR")
    row("MailboxGroupKey", u8(1) + u8(0) + u8(1) + MBOX_K + INBOX_K, slot=1, i=0, op=1,
        mbox_key="MBOX_K", inbox_key="INBOX_K")
    row("MailboxGroupKey_drop", u8(1) + u8(0) + u8(2) + bytes(64), slot=1, i=0, op=2, keys="64 zero bytes")


# --- §4.1/4.2 operations ----------------------------------------------------------------------
def cutoffs(account, devices_seqs, salt=SALT):
    """salt ‖ count ‖ (cut_id ‖ seq) × count, ascending by cut_id."""
    ents = sorted((DERIVE("cut", salt + account + d, 8), s) for d, s in devices_seqs)
    return salt + u8(len(ents)) + b"".join(c + u64(s) for c, s in ents)


def keys_list(pairs):
    """n ‖ (device_id ‖ op_key_hash) × n, ascending by device."""
    pairs = sorted(pairs)
    return u8(len(pairs)) + b"".join(d + h for d, h in pairs)


def name_field(s):
    b = s.encode()
    return u8(len(b)) + b


def desc_field(s):
    b = s.encode()
    return u16(len(b)) + b


def op_fields(kind, body, account, group_id, parents, device=DEVICE):
    parents = sorted(parents)
    return (u8(0x02) + u8(0x01) + group_id + account + device + u64(3) + u64(AT_MS)
            + u8(len(parents)) + b"".join(parents) + u8(kind) + u16(len(body)) + body)


def operations():
    out("4.1.op_key", "vk_sha256", hashlib.sha256(OP_KEY.vk).hexdigest())
    okh = DERIVE("op-key", OP_KEY.vk, 32)
    okh2 = DERIVE("op-key", OP_KEY_2.vk, 32)
    inp("4.1.op_key_hash", key="the pair of OP_SEED")
    out("4.1.op_key_hash", "value", okh)
    inp("4.1.op_key_hash_2", key="the pair of OP_SEED_2")
    out("4.1.op_key_hash_2", "value", okh2)
    jk = join_pair(JOIN_SEED)
    jkh = DERIVE("op-key", jk.vk, 32)
    inp("4.1.join_key", seed="JOIN_SEED")
    out("4.1.join_key", "vk_sha256", hashlib.sha256(jk.vk).hexdigest())
    out("4.1.join_key_hash", "value", jkh)
    parents = [PARENT_2, PARENT_1]
    nkeys = keys_list([(DEVICE, okh), (DEVICE_2, okh2)])
    NK = "2: DEVICE 4.1.op_key_hash, DEVICE_2 4.1.op_key_hash_2"
    acc_n_cuts = cutoffs(ACCOUNT_N, [(DEVICE, 41), (DEVICE_2, 17)])
    NC = "salt SALT; ACCOUNT_N DEVICE seq 41, ACCOUNT_N DEVICE_2 seq 17"
    own_cuts = cutoffs(ACCOUNT_V, [(DEVICE, 12)])
    pol = sorted([(DERIVE("cut", SALT + ACCOUNT_N + DEVICE, 8), 5), (DERIVE("cut", SALT + ACCOUNT_V + DEVICE, 8), 6)])
    rows = [
        (1, "Create", NONCE_C + u8(1) + u8(2) + u32(0) + name_field("Hikers") + desc_field("") + u8(0),
         dict(nonce="NONCE_C", who_may_write=1, who_may_add=2, timer_s=0, name="Hikers", description="", has_picture=0)),
        (1, "Create_picture", NONCE_C2 + u8(1) + u8(1) + u32(86400) + name_field("Hikers")
         + desc_field("Up hills") + u8(1) + OBJREF + anchors(1),
         dict(nonce="NONCE_C2", who_may_write=1, who_may_add=1, timer_s=86400, name="Hikers",
              description="Up hills", has_picture=1, object_ref="OBJREF", anchors="1 × ANCHOR")),
        (2, "Add", u8(1) + ACCOUNT_N + u64(3) + MAN_H + jkh + u8(0),
         dict(count=1, account="ACCOUNT_N", manifest_version=3, manifest_hash="MAN_H",
              join_key_hash="4.1.join_key_hash", by_link=0)),
        (3, "Remove", ACCOUNT_N + u8(0x01) + acc_n_cuts, dict(account="ACCOUNT_N", flags="01", cutoffs=NC)),
        (4, "Leave", own_cuts, dict(cutoffs="salt SALT; ACCOUNT_V DEVICE seq 12")),
        (5, "SetRole_admin", ACCOUNT_N + u8(2) + nkeys, dict(account="ACCOUNT_N", role=2, keys=NK)),
        (5, "SetRole_member", ACCOUNT_N + u8(1) + keys_list([]) + acc_n_cuts,
         dict(account="ACCOUNT_N", role=1, keys="0", cutoffs=NC)),
        (5, "SetRole_member_keys", ACCOUNT_N + u8(1) + keys_list([(DEVICE, okh)]) + acc_n_cuts,
         dict(account="ACCOUNT_N", role=1, keys="1: DEVICE 4.1.op_key_hash", cutoffs=NC)),
        (6, "Mute", ACCOUNT_N + u64(0) + acc_n_cuts, dict(account="ACCOUNT_N", until_ms=0, cutoffs=NC)),
        (7, "Unmute", ACCOUNT_N + cutoffs(ACCOUNT_N, []), dict(account="ACCOUNT_N", cutoffs="salt SALT; none")),
        (8, "SetPolicy_write", u8(0x01) + u8(2) + u8(0) + SALT + u16(2) + b"".join(c + u64(s) for c, s in pol),
         dict(fields="01", who_may_write=2, who_may_add=0, salt="SALT",
              list="ACCOUNT_N DEVICE seq 5, ACCOUNT_V DEVICE seq 6")),
        (8, "SetPolicy_add", u8(0x02) + u8(0) + u8(1) + bytes(8) + u16(0),
         dict(fields="02", who_may_write=0, who_may_add=1, salt="zero", count=0)),
        (9, "SetProfile_name", u8(0x01) + name_field("Hikers 2"), dict(fields="01", name="Hikers 2")),
        (9, "SetProfile_picture", u8(0x04) + u8(1) + OBJREF + anchors(2),
         dict(fields="04", has_picture=1, object_ref="OBJREF", anchors="2 × ANCHOR")),
        (9, "SetProfile_no_picture", u8(0x06) + desc_field("") + u8(0),
         dict(fields="06", description="", has_picture=0)),
        (10, "SetTimer", u32(86400), dict(timer_s=86400)),
        (11, "TransferOwner", ACCOUNT_N + u64(AT_MS + 5 * 86400000) + nkeys,
         dict(to="ACCOUNT_N", good_until_ms=AT_MS + 5 * 86400000, keys=NK)),
        (12, "Accept", H_OFFER, dict(op_hash="H_OFFER")),
        (14, "RotateSecret", DERIVE("secret-hash", GROUP_SECRET_2, 32) + DERIVE("secret-hash", DOOR_KEY_2, 32),
         dict(group_secret="GROUP_SECRET_2", door_key="DOOR_KEY_2")),
        (14, "RotateSecret_same_door", DERIVE("secret-hash", GROUP_SECRET_2, 32) + bytes(32),
         dict(group_secret="GROUP_SECRET_2", door_key="stays: zero")),
        (13, "Devices", u8(0x01) + MAN_H2 + OBJREF + anchors(1) + nkeys + u8(0),
         dict(flags="01 (with the join key of JOIN_SEED)", manifest_hash="MAN_H2", object_ref="OBJREF",
              anchors="1 × ANCHOR", keys=NK, revoked="none")),
        (13, "Devices_revoke", u8(0x00) + MAN_H3 + OBJREF + anchors(1) + keys_list([(DEVICE, okh)])
         + u8(1) + DEVICE_2,
         dict(flags="00", manifest_hash="MAN_H3", object_ref="OBJREF", anchors="1 × ANCHOR",
              keys="1: DEVICE 4.1.op_key_hash", revoked="DEVICE_2")),
    ]
    made = {}
    for kind, name, body, fields in rows:
        row = f"4.2.{kind:02d}.{name}"
        if kind == 1:
            f = op_fields(kind, body, ACCOUNT_V, bytes(32), [])
            inp(row, suite="02", fmt="01", group_id="zero", account="ACCOUNT_V", device="DEVICE",
                manifest_version=3, at_ms="AT_MS", parents="none", kind=kind)
        else:
            acc = ACCOUNT_N if kind == 13 else ACCOUNT_V
            f = op_fields(kind, body, acc, GROUP_ID, parents)
            inp(row, suite="02", fmt="01", group_id="GROUP_ID", account="ACCOUNT_N" if kind == 13 else "ACCOUNT_V",
                device="DEVICE", manifest_version=3, at_ms="AT_MS", parents="PARENT_1 PARENT_2", kind=kind)
        inp(row, **{f"body.{k}": v for k, v in fields.items()})
        inp(row, key="the pair of OP_SEED", signature="M0 hybrid, label op-sig, rnd zero")
        with_join = kind == 13 and body[0] & 1
        op_hash = DERIVE("op", f + okh + (jkh if with_join else b""), 32)
        sig = OP_KEY.sign(label("op-sig"), op_hash)
        whole = f + OP_KEY.vk + sig
        if with_join:
            whole += jk.vk + jk.sign(label("join-sig"), op_hash)
        out(row, "body", body)
        out(row, "fields", f)
        out(row, "op_hash", op_hash)
        out(row, "op", whole)
        made[name] = (f, op_hash, whole, with_join)
    return okh, okh2, jkh, made


# --- §4.4 log, state, state_tag -------------------------------------------------------------
def log_state(okh, okh2, made):
    heads = sorted([HEAD_2, HEAD_1])
    log = DERIVE("log-tag", GROUP_ID + b"".join(heads), 8)
    inp("4.4.log", group_id="GROUP_ID", heads="HEAD_1 HEAD_2")
    create_hash = made["Create"][1]
    owners = [ACCOUNT_V, ACCOUNT_N]
    people = sorted([
        (ACCOUNT_V, 2, 0, 4, keys_list([(DEVICE, okh)])),
        (ACCOUNT_N, 3, 0, 3, keys_list([(DEVICE, okh), (DEVICE_2, okh2)])),
    ])
    S = (GROUP_ID + u16(len(owners)) + b"".join(owners) + u16(len(people))
         + b"".join(a + u8(r) + u8(m) + u64(v) + k for a, r, m, v, k in people)
         + u8(1) + u8(2) + u32(0) + made["SetProfile_name"][1] + create_hash + bytes(32))
    inp("4.4.S", group_id="GROUP_ID", reigns=2, owners="ACCOUNT_V ACCOUNT_N",
        people="ACCOUNT_V role 2 muted 0 mv 4 keys 1: DEVICE 4.1.op_key_hash; "
               "ACCOUNT_N role 3 muted 0 mv 3 keys 2: DEVICE 4.1.op_key_hash, DEVICE_2 4.1.op_key_hash_2",
        who_may_write=1, who_may_add=2, timer_s=0, name="4.2.09.SetProfile_name op_hash",
        description="4.2.01.Create op_hash", picture="zero")
    state = DERIVE("state", S, 8)
    out("4.4.log", "value", log)
    out("4.4.S", "bytes", S)
    out("4.4.state", "value", state)
    out("4.4.state_tag", "value", DERIVE("state-tag", log + state, 8))
    return log, state


# --- §5 objects and direct links ------------------------------------------------------------
def group_object(kind, data, object_key, nonce):
    ad = u8(0x02) + u8(0x12) + GROUP_ID
    sealed = nonce + m5a_crypto.xchacha_seal(object_key, nonce, ad, u8(kind) + data)
    assert len(sealed) <= 98304
    h = BLAKE3(sealed)
    count = -(-len(sealed) // BACKUP_PIECE_DATA_MAX)
    pieces = [u8(0x02) + u8(i) + u8(count) + sealed[BACKUP_PIECE_DATA_MAX * i:BACKUP_PIECE_DATA_MAX * (i + 1)]
              for i in range(count)]
    tag_key = _b3.blake3(object_key, derive_key_context=MANIFEST_OBJECT).digest(length=32)
    tags = [KEYED(tag_key, u8(i))[:8] for i in range(count)]
    return sealed, h, pieces, tags


def show_object(row, sealed, h, pieces, tags, object_key):
    out(row, "sealed", sealed)
    out(row, "object_hash", h)
    out(row, "object_ref", object_key + h + u8(len(pieces)))
    for i, (p, t) in enumerate(zip(pieces, tags)):
        out(row, f"piece{i}", p)
        out(row, f"object_tag{i}", t)


def objects(okh, okh2, jkh, made, log, state):
    ok = OBJECT_KEY
    sealed1, h1, pieces1, tags1 = group_object(1, made["Add"][2], ok, NONCE_O1)
    inp("5.1.kind1", object_key="OBJECT_KEY", nonce="NONCE_O1", bytes="4.2.02.Add op")
    show_object("5.1.kind1", sealed1, h1, pieces1, tags1, ok)
    k3 = b""
    for name in ("Create", "Add", "Devices"):
        f, _, _, wj = made[name]
        item = okh + f + (jkh if wj else b"")
        k3 += u16(len(item)) + item
    sealed3, h3, pieces3, tags3 = group_object(3, k3, ok, NONCE_O3)
    inp("5.1.kind3", object_key="OBJECT_KEY", nonce="NONCE_O3",
        bytes="4.2.01.Create, 4.2.02.Add, 4.2.13.Devices, in that order, each with 4.1.op_key_hash")
    show_object("5.1.kind3", sealed3, h3, pieces3, tags3, ok)
    k6 = u8(2)
    for name in ("Add", "Devices"):
        f, oh, whole, wj = made[name]
        k6 += oh + u8(1 if wj else 0) + whole[len(f):]
    sealed6, h6, pieces6, tags6 = group_object(6, k6, ok, NONCE_O6)
    inp("5.1.kind6", object_key="OBJECT_KEY", nonce="NONCE_O6",
        bytes="the keys and signatures of 4.2.02.Add and 4.2.13.Devices")
    show_object("5.1.kind6", sealed6, h6, pieces6, tags6, ok)
    person_n = (ACCOUNT_N + u8(3) + u8(0) + u64(3) + MAN_H2 + u8(1) + OBJREF + anchors(2)
                + keys_list([(DEVICE, okh), (DEVICE_2, okh2)]))
    assert len(person_n) == 338
    person_v = (ACCOUNT_V + u8(2) + u8(0) + u64(4) + MAN_H3 + u8(0) + keys_list([(DEVICE, okh)]))
    people = sorted([person_v, person_n])
    refs = [(3, ok + h3 + u8(len(pieces3))), (6, ok + h6 + u8(len(pieces6)))]
    welcome = (u8(1) + GROUP_SECRET + GROUP_SECRET_2 + DOOR_KEY + bytes(32) + JOIN_SEED + log + state
               + u16(2) + H_OFFER + u8(len(refs)) + b"".join(u8(w) + r for w, r in refs)
               + u16(len(people)) + b"".join(people))
    inp("5.2.welcome_bytes", ver=1, group_secret="GROUP_SECRET", before="GROUP_SECRET_2", door_key="DOOR_KEY",
        door_before="zero", join_seed="JOIN_SEED", log="4.4.log", state="4.4.state", reigns=2,
        first_accepts="H_OFFER", refs="3 5.1.kind3 object_ref, 6 5.1.kind6 object_ref",
        people="ACCOUNT_V role 2 muted 0 mv 4 MAN_H3 has_ref 0 keys 1: DEVICE 4.1.op_key_hash; "
               "ACCOUNT_N role 3 muted 0 mv 3 MAN_H2 has_ref 1 OBJREF 2 × ANCHOR keys 2: DEVICE 4.1.op_key_hash, "
               "DEVICE_2 4.1.op_key_hash_2")
    out("5.2.welcome_bytes", "bytes", welcome)
    sealed2, h2, pieces2, tags2 = group_object(2, welcome, ok, NONCE_O2)
    inp("5.1.kind2", object_key="OBJECT_KEY", nonce="NONCE_O2", bytes="5.2.welcome_bytes")
    show_object("5.1.kind2", sealed2, h2, pieces2, tags2, ok)
    k7 = u16(1) + person_n
    sealed7, h7, pieces7, tags7 = group_object(7, k7, ok, NONCE_O7)
    inp("5.1.kind7", object_key="OBJECT_KEY", nonce="NONCE_O7", bytes="people 1, the person ACCOUNT_N of 5.2")
    show_object("5.1.kind7", sealed7, h7, pieces7, tags7, ok)
    seal_key = DERIVE("door-seal", DOOR_KEY, 32)
    plain = ACCOUNT_N + u64(3) + OBJREF + anchors(1)
    plain += bytes(32 + 8 + 65 + 1 + 3 * 50 - len(plain))
    assert len(plain) == 256
    notice = u8(0x02) + u8(0x03) + NONCE_DOOR + m5a_crypto.xchacha_seal(seal_key, NONCE_DOOR,
                                                                        u8(0x02) + u8(0x03) + GROUP_ID, plain)
    assert len(notice) == 298
    inp("5.3.door_notice", door_key="DOOR_KEY", nonce="NONCE_DOOR", account_id="ACCOUNT_N", manifest_version=3,
        object_ref="OBJREF", anchors="1 × ANCHOR", group_id="GROUP_ID")
    out("5.3.door_notice", "bytes", notice)
    gr = GROUP_ID[:8]
    inp("5.4.1.Took", ver=1, group_ref="1.group_ref", E="E_X", frm=100, to=40000, answer=1)
    out("5.4.1.Took", "body", u8(1) + gr + E_X + u16(100) + u16(40000) + u8(1))
    inp("5.4.2.Served", ver=1, group_ref="1.group_ref", E="E_X", frm=100, to=40000, acks=3)
    out("5.4.2.Served", "body", u8(1) + gr + E_X + u16(100) + u16(40000) + u16(3))
    inp("5.4.3.AskObject", ver=1, group_ref="1.group_ref", count=1, object_hash="5.1.kind1 object_hash")
    out("5.4.3.AskObject", "body", u8(1) + gr + u8(1) + h1)
    inp("5.4.4.Object", ver=1, group_ref="1.group_ref", object_hash="5.1.kind1 object_hash", piece="5.1.kind1 piece0")
    out("5.4.4.Object", "body", u8(1) + gr + h1 + pieces1[0])
    return h1, ok, len(pieces1)


# --- §6 own devices, backup -----------------------------------------------------------------
def own(secret_id, okh, made, oref):
    def row(name, body, **f):
        inp(name, **f)
        out(name, "body", body)
    row("6.sync40.GroupJoined", GROUP_ID + oref + anchors(1), group_id="GROUP_ID",
        object_ref="5.1.kind1 object_ref", anchors="1 × ANCHOR")
    row("6.sync41.GroupGone", GROUP_ID + u8(2), group_id="GROUP_ID", why=2)
    row("6.sync42.GroupOpKey", GROUP_ID + okh, group_id="GROUP_ID", op_key_hash="4.1.op_key_hash")
    row("6.sync43.GroupSecretHeld", GROUP_ID + GROUP_SECRET + DOOR_KEY + H_ROTATE, group_id="GROUP_ID",
        secret="3.Secret payload")
    row("6.sync44.GroupOfferBack", GROUP_ID + made["TransferOwner"][1] + oref, group_id="GROUP_ID",
        op_hash="4.2.11.TransferOwner op_hash", object_ref="5.1.kind1 object_ref")
    row("6.sync45.GroupRead", GROUP_ID + MID_1, group_id="GROUP_ID", message_id="MID_1")
    row("6.sync46.GroupSetting", GROUP_ID + u64(AT_MS + 3600000) + u8(0), group_id="GROUP_ID",
        silent_until_ms=AT_MS + 3600000, flags="00")
    row("6.devlink32.Group", GROUP_ID + GROUP_SECRET + GROUP_SECRET_2 + DOOR_KEY + bytes(32) + u64(8)
        + u64(AT_MS) + u8(0), group_id="GROUP_ID", secret="GROUP_SECRET", before="GROUP_SECRET_2",
        door_key="DOOR_KEY", door_before="zero", next_seq=8, joined_ms="AT_MS", flags="00")
    row("6.devlink33.GroupOp", made["Add"][2], op="4.2.02.Add op")
    row("6.devlink34.GroupReign", GROUP_ID + u16(1) + H_OFFER, group_id="GROUP_ID", number=1, op_hash="H_OFFER")
    row("6.devlink35.GroupChain", GROUP_ID + ACCOUNT_N + DEVICE + u32(3) + u32(5) + CK + HINT_KEY + SK_PUB + u64(9),
        group_id="GROUP_ID", account="ACCOUNT_N", device="DEVICE", sender_key="3.SenderKey payload")
    row("6.devlink36.GroupCutoff", GROUP_ID + ACCOUNT_N + DEVICE + u64(41), group_id="GROUP_ID",
        account="ACCOUNT_N", device="DEVICE", seq=41)
    row("6.devlink37.GroupMailbox", ACCOUNT_N + u8(1) + u8(0) + u8(1) + MBOX_K + INBOX_K, owner="ACCOUNT_N",
        mailbox_group_key="3.MailboxGroupKey payload")
    row("6.devlink38.GroupSaid", GROUP_ID + ACCOUNT_N + DEVICE + okh, group_id="GROUP_ID", account="ACCOUNT_N",
        device="DEVICE", op_key_hash="4.1.op_key_hash")
    name = "Hikers".encode()
    sec10 = GROUP_ID + GROUP_SECRET + DOOR_KEY + u8(len(name)) + name.ljust(64, b"\0") + u64(AT_MS) + u8(0)
    assert len(sec10) == 170
    inp("6.backup10", group_id="GROUP_ID", group_secret="GROUP_SECRET", door_key="DOOR_KEY", name="Hikers",
        joined_ms="AT_MS", flags="00")
    out("6.backup10", "entry", sec10)


def main():
    secret_id, ik, dtag, mtags, subs, door_tag = keys_and_tags()
    gp = messages(secret_id)
    env = envelope(gp)
    covers(ik, dtag, mtags, subs, door_tag, env)
    control(secret_id)
    okh, okh2, jkh, made = operations()
    log, state = log_state(okh, okh2, made)
    h1, object_key, n1 = objects(okh, okh2, jkh, made, log, state)
    own(secret_id, okh, made, object_key + h1 + u8(n1))
    head = ["# M5b-layouts §1-§6, fourth draft (5c7961ff), vectors with their inputs. Reference implementor.",
            "# DERIVE(name, x, n) = BLAKE3 derive_key with context hushpeer/v1/group/<name>; KEYED = BLAKE3 keyed.",
            "# Signatures: M0's hybrid sign(label, msg), ML-DSA rnd = 32 zero bytes; Ed25519 alone over",
            "# u8(len label) ‖ label ‖ sign_pub ‖ msg. object_tag(i) with M5a's identity/manifest-object.",
            "# A value longer than 320 B is given as 'len <n> sha256 <hex>'."]
    text = "\n".join(head + INPUTS + lines) + "\n"
    for c, r in (("\u2016", "||"), ("\u00d7", "x"), ("\u00a7", "s."), ("\u2013", "-"), ("\u2026", "...")):
        text = text.replace(c, r)
    sys.stdout.write(text)
    if len(sys.argv) > 1:
        with open(sys.argv[1], "w", encoding="ascii", newline="\n") as fh:
            fh.write(text)


if __name__ == "__main__":
    main()
