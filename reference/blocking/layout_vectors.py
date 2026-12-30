"""Vectors for docs/spec/M5c-layouts.md (a65adaa8) sections 1 to 4 and 6's backup sections 3 and 11,
with docs/spec/M5c-blocking.md for the meaning, from the text alone. BlockedBy is keyed by
account || s_id || state. Version 2: SYNC_VERSION is 3, and "the header stays", so ver = 0x03;
ops that a decoder must refuse ("R." rows), each with the one rule that it breaks. Version 3,
orch's rulings on v2: `public` says whether the copy counts as public, so a key of kind public
always has 1; a kind above 1 is refused; `again` is 0 or 1; two marks of a Mark are distinct.
Version 4 (orch, 2026-12-31): HeardAhead (kind 28) goes, so its row and its op in section 11 too;
with HP_HEARD_AHEAD=1 they come back (v3, e51a4cae).

    python layout_vectors.py [results_path]

The file says its own inputs, as the M5b one does:
- `input <NAME>=<value>`: every made-up value, once, at the top, in full;
- `<row> in.<field>=<value>`: a row's fields in the order of the layout (a NAME, a number, hex, or
  another row's result);
- `<row> <name>=<value>`: the results; longer than 320 B as `len <n> sha256 <hex>`.

Sync ops (section 4) are given whole, with M5a's header (ver 0x03 || kind || counter (8) ||
device_id (16) || len (4) || body), their key, and key_hash(kind, key) under a made-up
sync_hash_key (M5a §4.4; reference/session/sync_wire.py). The Setting op (id 5) is left out: its
body is M5a §7.3's, not this text's.
"""
from __future__ import annotations

import hashlib
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "session"))
import prims  # noqa: E402

HEARD_AHEAD = os.environ.get("HP_HEARD_AHEAD") == "1"
SYNC_VERSION = 0x03                  # M5c-layouts s.4 and s.7; M5a's header otherwise

INVITE_KEY_LISTEN = "hushpeer/v1/invite/key-listen"
INVITE_KEY_TAG = "hushpeer/v1/invite/key-tag"       # spec §3.1
INVITE_KEY_MASK = "hushpeer/v1/invite/key-mask"     # spec §3.1
INTRO_WORD = "hushpeer/v1/intro/word"
INTRO_TAG = "hushpeer/v1/intro/tag"
BLOCK_ID = "hushpeer/v1/block/id"
BLOCK_TAG = "hushpeer/v1/block/tag"
BLOCK_SEAL = "hushpeer/v1/block/seal"


def DERIVE(label, data):
    return prims.derive(label, data, 32)


def KEYED(key, data):
    return prims.keyed_hash(key, data, 32)


def pat(b, n):
    return bytes((b + i) % 256 for i in range(n))


def u8(x):
    return x.to_bytes(1, "big")


def u16(x):
    return x.to_bytes(2, "big")


def u32(x):
    return x.to_bytes(4, "big")


def u64(x):
    return x.to_bytes(8, "big")


lines, INPUTS = [], []


def fmt(v):
    if isinstance(v, (bytes, bytearray)):
        return v.hex() if len(v) <= 320 else f"len {len(v)} sha256 {hashlib.sha256(v).hexdigest()}"
    return str(v)


def I(name, value):
    INPUTS.append(f"input {name}={value.hex() if isinstance(value, bytes) else value}")
    return value


def out(row, name, value):
    lines.append(f"{row} {name}={fmt(value)}")


def inp(row, **fields):
    for k, v in fields.items():
        lines.append(f"{row} in.{k}={v if isinstance(v, str) else fmt(v)}")


# --- inputs ---------------------------------------------------------------------------------
BLOCK_S = I("BLOCK_S", pat(0x10, 32))          # the block secret S
ACCOUNT_B = I("ACCOUNT_B", pat(0x30, 32))      # the blocked account
ACCOUNT_V = I("ACCOUNT_V", pat(0x50, 32))      # V, whose link it is
ACCOUNT_N = I("ACCOUNT_N", pat(0x70, 32))      # Nora, introduced
ACCOUNT_C = I("ACCOUNT_C", pat(0x90, 32))      # Clara, the friend
KEY_SECRET = I("KEY_SECRET", pat(0xA0, 32))    # the link's key secret
REINTRO_SECRET = I("REINTRO_SECRET", pat(0xB0, 32))
TAG_KEY_C = I("TAG_KEY_C", pat(0xC0, 32))      # Clara's tag_key
TAG_KEY_V = I("TAG_KEY_V", pat(0xD0, 32))      # V's tag_key
P_SECRET = I("P_SECRET", pat(0xE0, 32))        # a device's secret p
R_MARK = I("R_MARK", pat(0x01, 4))
R_MARK_2 = I("R_MARK_2", pat(0x11, 4))
R30_GIVEN = I("R30_GIVEN", 0x0123_4567)        # 30 drawn bits of a given key
R30_PUBLIC = I("R30_PUBLIC", 0x2ABC_DEF1)      # of a public one
DAY = I("DAY", 20817)                          # 2026-12-30
INTRO_N = I("INTRO_N", 3)
DEVICE_A = I("DEVICE_A", pat(0x41, 16))        # the device that writes the op
DEVICE_B = I("DEVICE_B", pat(0x51, 16))
DEVICE_T1 = I("DEVICE_T1", pat(0x61, 16))      # devices of B that were told
DEVICE_T2 = I("DEVICE_T2", pat(0x71, 16))
COUNTER = I("COUNTER", 42)
AT_MS = I("AT_MS", 1767139200000)
SYNC_HASH_KEY = I("SYNC_HASH_KEY", pat(0x21, 32))
LINK_TAG = I("LINK_TAG", pat(0x81, 8))         # the invite tag
GROUP_ID = I("GROUP_ID", pat(0x91, 32))
FREE_SEED = I("FREE_SEED", pat(0x5A, 32))      # the free places of a list: DERIVE("hushpeer/v1/test/free", seed || u8(i))[..8]


def free_marks():
    """128 places: two real marks (the R_MARK and R_MARK_2 marks of P_SECRET for V) and 126 made
    from FREE_SEED; strictly ascending."""
    real = [mark(R_MARK), mark(R_MARK_2)]
    free = [prims.derive("hushpeer/v1/test/free", FREE_SEED + u8(i), 32)[:8] for i in range(126)]
    ms = sorted(set(real + free))
    assert len(ms) == 128
    return ms


def mark(r):
    return r + KEYED(P_SECRET, r + ACCOUNT_V)[:4]


# --- §1 keys ---------------------------------------------------------------------------------
def keys():
    s = KEYED(BLOCK_S, ACCOUNT_B)
    inp("1.s", S="BLOCK_S", account="ACCOUNT_B")
    out("1.s", "value", s)
    inp("1.s_id", s="1.s")
    out("1.s_id", "value", DERIVE(BLOCK_ID, s)[:8])
    for i in range(4):
        inp(f"1.key_tag{i}", key_secret="KEY_SECRET", i=i)
        out(f"1.key_tag{i}", "value", DERIVE(INVITE_KEY_LISTEN, KEY_SECRET + u8(i))[:8])
    words = {}
    for kind, r30, name in ((0, R30_GIVEN, "given"), (1, R30_PUBLIC, "public")):
        plain = u32((kind << 30) | r30)
        tag = KEYED(DERIVE(INVITE_KEY_TAG, KEY_SECRET), plain)[:12]
        mask = KEYED(DERIVE(INVITE_KEY_MASK, KEY_SECRET), tag)[:4]
        word = bytes(a ^ b for a, b in zip(plain, mask)) + tag
        row = f"1.key_word_{name}"
        inp(row, key_secret="KEY_SECRET", kind=kind, r30=f"R30_{name.upper()}",
            labels="hushpeer/v1/invite/key-tag, key-mask (spec 3.1)")
        out(row, "number", plain)
        out(row, "word", word)
        words[name] = (plain, word)
    iw = {}
    for acc, name in ((ACCOUNT_N, "named"), (bytes(32), "unnamed")):
        k = DERIVE(INTRO_WORD, REINTRO_SECRET + TAG_KEY_C)
        w = KEYED(k, ACCOUNT_V + u32(DAY) + u8(INTRO_N) + acc)[:16]
        row = f"1.intro_word_{name}"
        inp(row, reintro_secret="REINTRO_SECRET", tag_key="TAG_KEY_C", V="ACCOUNT_V", day="DAY", n="INTRO_N",
            account="ACCOUNT_N" if acc != bytes(32) else "32 zero bytes")
        out(row, "word", w)
        iw[name] = w
    week = DAY // 7
    itag = DERIVE(INTRO_TAG, TAG_KEY_V + u32(week))[:8]
    inp("1.intro_tag", tag_key="TAG_KEY_V", week=f"DAY / 7 = {week}")
    out("1.intro_tag", "value", itag)
    inp("1.intro_days", today="DAY")
    out("1.intro_days", "days", " ".join(str(d) for d in range(DAY - 7, DAY + 2)))
    s_ = s
    inp("1.unblock", s="1.s", w=f"DAY / 7 = {week}")
    out("1.unblock", "tag", DERIVE(BLOCK_TAG, s_ + u32(week))[:8])
    out("1.unblock", "key", DERIVE(BLOCK_SEAL, s_ + u32(week)))
    for r, name in ((R_MARK, "mark"), (R_MARK_2, "mark_2")):
        inp(f"1.{name}", p="P_SECRET", r=f"R_{name.upper()}", V="ACCOUNT_V")
        out(f"1.{name}", "value", mark(r))
    return s, words, iw, itag


# --- §2 the link and what is behind it -------------------------------------------------------
def link(words, iw, itag):
    plain, word = words["given"]
    i = int.from_bytes(plain, "big") & 3
    ktag = DERIVE(INVITE_KEY_LISTEN, KEY_SECRET + u8(i))[:8]
    inp("2.invite_tail_key", word_kind=1, word="1.key_word_given word", tag=f"1.key_tag{i} (the number's lowest two bits)")
    out("2.invite_tail_key", "bytes", u8(1) + word + ktag)
    inp("2.invite_tail_intro", word_kind=2, word="1.intro_word_named word", tag="1.intro_tag")
    out("2.invite_tail_intro", "bytes", u8(2) + iw["named"] + itag)
    inp("2.request_tail_key", word_kind=1, word="1.key_word_given word", zero=2)
    out("2.request_tail_key", "bytes", u8(1) + word + bytes(2))
    inp("2.request_tail_one_time", all="zero")
    out("2.request_tail_one_time", "bytes", bytes(19))
    ms = free_marks()
    inp("2.bundle_marks", marks="1.mark, 1.mark_2 and 126 of FREE_SEED, strictly ascending")
    out("2.bundle_marks", "bytes", b"".join(ms))
    return ms


# --- §3 content objects ------------------------------------------------------------------------
def content(s, ms):
    inp("3.0x1F.BlockNotice", kind=1, s="1.s")
    out("3.0x1F.BlockNotice", "payload", u8(1) + s)
    inp("3.0x20.Marks_1", count=1, marks="1.mark")
    out("3.0x20.Marks_1", "payload", u8(1) + mark(R_MARK))
    inp("3.0x20.Marks_2", count=2, marks="1.mark 1.mark_2")
    out("3.0x20.Marks_2", "payload", u8(2) + mark(R_MARK) + mark(R_MARK_2))
    inp("3.0x21.DoorList", marks="2.bundle_marks")
    out("3.0x21.DoorList", "payload", b"".join(ms))


# --- §4 sync ops -------------------------------------------------------------------------------
def fixed(s, n):
    b = s.encode()
    return u8(len(b)) + b.ljust(n, b"\0")


def encode_op(kind, counter, device, body):
    return u8(SYNC_VERSION) + u8(kind) + u64(counter) + device + u32(len(body)) + body


def zero(b):
    return b == bytes(len(b))


def check(kind, body):
    """The rules of s.4 that a decoder can check on one body; None if good, else the rule broken."""
    size = {5: 203, 23: 79, 24: 65, 25: 32, 26: 152, 27: 40, 28: 33, 29: 1536, 31: 77}
    if len(body) != size[kind]:
        return "length"
    if kind == 5:
        if zero(body[42:74]):
            return "S zero"
        if not 1 <= body[40] <= 3:
            return "source outside 1 to 3 (M5a)"
        if body[41] > 1:
            return "again not 0 or 1"
        n = body[74]
        if n > 8:
            return "told_count above 8"
        told = [body[75 + 16 * i: 91 + 16 * i] for i in range(8)]
        if any(zero(t) for t in told[:n]):
            return "a told device zero"
        if any(a >= b for a, b in zip(told[:n], told[1:n])):
            return "told not strictly ascending"
        if not all(zero(t) for t in told[n:]):
            return "a free told place not zero"
    elif kind == 23:
        way, by, tail = body[40], body[41:73], body[73:]
        if not 1 <= way <= 4:
            return "way"
        if way in (1, 2) and not zero(by[4:]):
            return "by of a key not u32 || 28 zero bytes"
        if way in (3, 4) and zero(by):
            return "by zero for a group or a friend"
        if way != 4 and not zero(tail):
            return "day, n, named not zero for a way other than a friend"
        if tail[5] > 1:
            return "named not 0 or 1"
    elif kind == 24:
        c, m1, m2 = body[48], body[49:57], body[57:65]
        if c not in (1, 2):
            return "count not 1 or 2"
        if c == 1 and not zero(m2):
            return "second place not zero with one mark"
        if c == 2 and m1 == m2:
            return "two marks the same"
    elif kind == 26:
        number, link, public, to_kind, to = body[0:4], body[4:12], body[20], body[21], body[22:54]
        if zero(link):
            return "link zero"
        if public > 1:
            return "public not 0 or 1"
        if number[0] >> 6 > 1:
            return "kind of the key above 1"
        if number[0] >> 6 == 1 and public == 0:
            return "public = 0 on a key whose kind is public"
        if to_kind > 2:
            return "to_kind"
        if (to_kind == 0) != zero(to):
            return "to zero and to_kind unknown not together"
        app, note = body[54:87], body[87:154]
        if app[0] > 32 or not zero(app[1 + app[0]:]) or note[0] > 64 or not zero(note[1 + note[0]:]):
            return "app or note: length or zeros behind the text"
    elif kind == 28:
        if body[0] not in (5, 23, 27):
            return "kind not 5, 23 or 27"
    elif kind == 29:
        ms = [body[12 * i: 12 * i + 8] for i in range(128)]
        if any(a >= b for a, b in zip(ms, ms[1:])):
            return "marks not strictly ascending"
    elif kind == 31:
        state, s = body[44], body[45:77]
        if state not in (1, 2):
            return "state not 1 or 2"
        if (state == 2) != zero(s):
            return "s zero and state ended not together"
    return None


OPS, BODIES, ROWS = [], {}, []


def sync_op(row, kind, body, key, fields, device=DEVICE_A, counter=COUNTER):
    inp(row, header=f"ver 03, kind {kind}, counter {counter}, device_id "
                    f"{'DEVICE_A' if device == DEVICE_A else 'DEVICE_B'}")
    inp(row, **{f"body.{k}": v for k, v in fields.items()})
    assert check(kind, body) is None, (row, check(kind, body))
    op = encode_op(kind, counter, device, body)
    OPS.append((kind, key, op))
    BODIES[row] = body
    ROWS.append(row)
    out(row, "body", body)
    out(row, "op", op)
    out(row, "key", key)
    out(row, "key_hash", prims.keyed_hash(SYNC_HASH_KEY, u8(kind) + key, 8))   # M5a s.4.4, any kind
    return op


def ops(s, words, ms):
    told = [DEVICE_T1, DEVICE_T2]
    body = (ACCOUNT_B + u64(AT_MS) + u8(1) + u8(0) + BLOCK_S + u8(len(told)) + b"".join(sorted(told))
            + bytes(16 * (8 - len(told))))
    assert len(body) == 203
    sync_op("4.05.Block", 5, body, ACCOUNT_B + u64(COUNTER) + DEVICE_A,
            dict(account="ACCOUNT_B", blocked_ms="AT_MS", source=1, again=0, S="BLOCK_S", told_count=2,
                 told="DEVICE_T1 DEVICE_T2, then 6 x 16 zero bytes"))
    plain, _ = words["given"]
    by = plain + bytes(28)
    body = ACCOUNT_B + u64(AT_MS) + u8(1) + by + u32(0) + u8(0) + u8(0)
    assert len(body) == 79
    sync_op("4.23.Came_key", 23, body, ACCOUNT_B + u64(AT_MS) + u8(1) + by[:15],
            dict(account="ACCOUNT_B", at_ms="AT_MS", way=1, by="1.key_word_given number || 28 zero bytes",
                 day=0, n=0, named=0))
    body = ACCOUNT_N + u64(AT_MS + 60000) + u8(4) + ACCOUNT_C + u32(DAY) + u8(INTRO_N) + u8(1)
    sync_op("4.23.Came_friend", 23, body, ACCOUNT_N + u64(AT_MS + 60000) + u8(4) + ACCOUNT_C[:15],
            dict(account="ACCOUNT_N", at_ms="AT_MS + 60000", way=4, by="ACCOUNT_C", day="DAY", n="INTRO_N",
                 named=1))
    body = ACCOUNT_B + DEVICE_T1 + u8(2) + mark(R_MARK) + mark(R_MARK_2)
    sync_op("4.24.Mark_2", 24, body, ACCOUNT_B + DEVICE_T1,
            dict(account="ACCOUNT_B", device_id="DEVICE_T1", count=2, marks="1.mark 1.mark_2"))
    body = ACCOUNT_B + DEVICE_T2 + u8(1) + mark(R_MARK) + bytes(8)
    sync_op("4.24.Mark_1", 24, body, ACCOUNT_B + DEVICE_T2,
            dict(account="ACCOUNT_B", device_id="DEVICE_T2", count=1, marks="1.mark, then 8 zero bytes"))
    sync_op("4.25.Answered", 25, ACCOUNT_N, ACCOUNT_N, dict(account="ACCOUNT_N"))
    body = (plain + LINK_TAG + u64(AT_MS) + u8(0) + u8(1) + ACCOUNT_N + fixed("Signal", 32)
            + fixed("for Nora", 64))
    assert len(body) == 4 + 8 + 8 + 1 + 1 + 32 + 33 + 65
    sync_op("4.26.LinkShared", 26, body, plain,
            dict(number="1.key_word_given number", link="LINK_TAG", shared_ms="AT_MS", public=0, to_kind=1,
                 to="ACCOUNT_N", app="Signal (length, then 32 B zero padded)",
                 note="for Nora (length, then 64 B zero padded)"))
    pplain, _ = words["public"]
    body = (pplain + LINK_TAG + u64(AT_MS) + u8(1) + u8(0) + bytes(32) + fixed("", 32) + fixed("", 64))
    sync_op("4.26.LinkShared_public", 26, body, pplain,
            dict(number="1.key_word_public number", link="LINK_TAG", shared_ms="AT_MS", public=1, to_kind=0,
                 to="32 zero bytes", app="empty (length 0, then 32 zero bytes)",
                 note="empty (length 0, then 64 zero bytes)"))
    body = (plain + LINK_TAG + u64(AT_MS + 86400000) + u8(1) + u8(2) + GROUP_ID + fixed("Signal", 32)
            + fixed("", 64))
    sync_op("4.26.LinkShared_given_made_public", 26, body, plain,
            dict(number="1.key_word_given number", link="LINK_TAG", shared_ms="AT_MS + 86400000", public=1,
                 to_kind=2, to="GROUP_ID", app="Signal (length, then 32 B zero padded)",
                 note="empty (length 0, then 64 zero bytes)"))
    for g, name in ((bytes(32), "open_now"), (GROUP_ID, "group")):
        body = g + u64(AT_MS)
        sync_op(f"4.27.DoorOpened_{name}", 27, body, body,
                dict(group="32 zero bytes" if g == bytes(32) else "GROUP_ID", at_ms="AT_MS"))
    body = u8(5) + u64(COUNTER) + DEVICE_A + u64(AT_MS - 3600000)
    if HEARD_AHEAD:
        sync_op("4.28.HeardAhead", 28, body, u8(5) + u64(COUNTER) + DEVICE_A + DEVICE_B,
                dict(kind=5, counter="COUNTER", device_id="DEVICE_A", heard_ms="AT_MS - 3600000",
                     maker="DEVICE_B (the header's device)"), device=DEVICE_B, counter=7)
    until = [DAY + 730 - (i % 90) for i in range(128)]
    body = b"".join(m + u32(t) for m, t in zip(ms, until))
    sync_op("4.29.DoorList", 29, body, bytes(1),
            dict(entries="2.bundle_marks in order, each with until = DAY + 730 - (i mod 90), i its place 0..127"))
    s_id = DERIVE(BLOCK_ID, s)[:8]
    body = ACCOUNT_V + s_id + u32(DAY) + u8(1) + s
    sync_op("4.31.BlockedBy_stands", 31, body, ACCOUNT_V + s_id + u8(1),
            dict(account="ACCOUNT_V", s_id="1.s_id", day="DAY", state=1, s="1.s"))
    body = ACCOUNT_V + s_id + u32(DAY + 5) + u8(2) + bytes(32)
    sync_op("4.31.BlockedBy_ended", 31, body, ACCOUNT_V + s_id + u8(2),
            dict(account="ACCOUNT_V", s_id="1.s_id", day="DAY + 5", state=2, s="zero"), counter=COUNTER + 1)


# --- ops that must be refused -----------------------------------------------------------------
def put(b, at, new):
    return b[:at] + new + b[at + len(new):]


def refusals():
    B = BODIES
    blk, came_k, came_f = B["4.05.Block"], B["4.23.Came_key"], B["4.23.Came_friend"]
    ls, by_s, by_e = B["4.26.LinkShared"], B["4.31.BlockedBy_stands"], B["4.31.BlockedBy_ended"]
    lsp = B["4.26.LinkShared_public"]
    group = ACCOUNT_B + u64(AT_MS) + u8(3) + GROUP_ID + bytes(6)
    assert check(23, group) is None
    cases = [
        # 1. LinkShared
        ("26.to_unknown_not_zero", 26, "4.26.LinkShared with to_kind = 0", put(ls, 21, u8(0))),
        ("26.to_account_zero", 26, "4.26.LinkShared with to = 32 zero bytes", put(ls, 22, bytes(32))),
        ("26.to_group_zero", 26, "4.26.LinkShared with to_kind = 2 and to = 32 zero bytes",
         put(put(ls, 21, u8(2)), 22, bytes(32))),
        ("26.link_zero", 26, "4.26.LinkShared with link = 8 zero bytes", put(ls, 4, bytes(8))),
        ("26.public_kind_public_0", 26, "4.26.LinkShared_public with public = 0", put(lsp, 20, u8(0))),
        ("26.kind_2", 26, "4.26.LinkShared with number's top two bits 10 (kind 2)",
         put(ls, 0, u8((ls[0] & 0x3F) | 0x80))),
        # 2. Came
        ("23.group_zero", 23, "a Came by a group (way 3, by GROUP_ID, the rest as 4.23.Came_key) with by = 32 zero bytes",
         put(group, 41, bytes(32))),
        ("23.friend_zero", 23, "4.23.Came_friend with by = 32 zero bytes", put(came_f, 41, bytes(32))),
        ("23.key_by_tail", 23, "4.23.Came_key with by[31] = 01", put(came_k, 72, u8(1))),
        ("23.key_with_day", 23, "4.23.Came_key with day = DAY", put(came_k, 73, u32(DAY))),
        # 3. Block
        ("05.told_descending", 5, "4.05.Block with told = DEVICE_T2 DEVICE_T1",
         put(blk, 75, DEVICE_T2 + DEVICE_T1)),
        ("05.told_twice", 5, "4.05.Block with told = DEVICE_T1 DEVICE_T1", put(blk, 91, DEVICE_T1)),
        ("05.told_zero", 5, "4.05.Block with told = 16 zero bytes, DEVICE_T2", put(blk, 75, bytes(16))),
        ("05.free_place", 5, "4.05.Block with told_count = 1 (DEVICE_T2 in a free place)", put(blk, 74, u8(1))),
        ("05.S_zero", 5, "4.05.Block with S = 32 zero bytes", put(blk, 42, bytes(32))),
        ("05.again_2", 5, "4.05.Block with again = 2", put(blk, 41, u8(2))),
        # 4. BlockedBy
        ("31.stands_s_zero", 31, "4.31.BlockedBy_stands with s = 32 zero bytes", put(by_s, 45, bytes(32))),
        ("31.ended_s_kept", 31, "4.31.BlockedBy_ended with s = 1.s", put(by_e, 45, by_s[45:])),
        ("31.state_3", 31, "4.31.BlockedBy_ended with state = 3", put(by_e, 44, u8(3))),
    ]
    for name, kind, change, body in cases:
        why = check(kind, body)
        assert why is not None, name
        row = f"R.{name}"
        inp(row, change=change)
        out(row, "op", encode_op(kind, COUNTER, DEVICE_A, body))
        out(row, "refused", why)


# --- s.6 backup sections 3 and 11 ----------------------------------------------------------------
def section(n, entries):
    return u8(n) + u16(len(entries)) + b"".join(entries)


def backup():
    blocks = [  # (counter, device, account, blocked_ms, source, again, S)
        (COUNTER, DEVICE_A, ACCOUNT_B, AT_MS, 1, 0, BLOCK_S),
        (7, DEVICE_B, ACCOUNT_B, AT_MS - 86400000, 2, 1, BLOCK_S),
    ]
    entries = []
    for c, d, a, t, src, ag, S in blocks:
        e = u64(c) + d + a + u64(t) + u8(src) + u8(ag) + S
        assert len(e) == 98
        entries.append((a + u64(c) + d, e))
    entries.sort()
    row = "6.backup_block"
    inp(row, counter="COUNTER", device_id="DEVICE_A", account="ACCOUNT_B", blocked_ms="AT_MS", source=1, again=0,
        S="BLOCK_S", note="the block of 4.05.Block")
    out(row, "entry", next(e for _, e in entries if e[8:24] == DEVICE_A))
    row = "6.section_3"
    inp(row, entries="6.backup_block and (counter 7, DEVICE_B, ACCOUNT_B, AT_MS - 86400000, source 2, again 1, "
                     "BLOCK_S), by account || counter || device_id")
    inp(row, layout="section (1) = 3 || count (2) || entries (M5a s.6.2)")
    out(row, "bytes", section(3, [e for _, e in entries]))
    keep = ["4.23.Came_key", "4.23.Came_friend", "4.24.Mark_2", "4.24.Mark_1", "4.27.DoorOpened_open_now",
            "4.27.DoorOpened_group"] + (["4.28.HeardAhead"] if HEARD_AHEAD else []) + [
            "4.29.DoorList", "4.31.BlockedBy_stands", "4.31.BlockedBy_ended"]
    by_row = dict(zip(ROWS, OPS))
    chosen = sorted((by_row[r][0], by_row[r][1], r, by_row[r][2]) for r in keep)
    keys = [(k, key) for k, key, _, _ in chosen]
    assert len(set(keys)) == len(keys)
    row = "6.section_11"
    inp(row, ops=" ".join(r for _, _, r, _ in chosen))
    inp(row, layout="section (1) = 11 || count (2) || (len (2) || op) x count, strictly ascending by kind, then key")
    out(row, "bytes", section(11, [u16(len(op)) + op for _, _, _, op in chosen]))


def main():
    s, words, iw, itag = keys()
    ms = link(words, iw, itag)
    content(s, ms)
    ops(s, words, ms)
    refusals()
    backup()
    head = ["# M5c-layouts s.1 to s.4 and s.6's backup sections 3 and 11, a65adaa8, with orch's rulings on v2"
            + (". Vectors with their inputs, v3." if HEARD_AHEAD else ", without HeardAhead (kind 28). Vectors with their inputs, v4."),
            "# DERIVE(label, x) = BLAKE3 derive_key, 32 B; KEYED = BLAKE3 keyed, 32 B; [..n] the first n bytes.",
            "# Sync ops: M5a header ver 0x03 (SYNC_VERSION 3) || kind || counter (8) || device_id (16) || len (4) || body;",
            "# key_hash = BLAKE3 keyed(sync_hash_key, u8(kind) || key)[..8] (M5a s.4.4). Long values: 'len <n> sha256 <hex>'.",
            "# R.<name>: an op (header as above, counter COUNTER, DEVICE_A) that a decoder must refuse, and the rule it breaks."]
    text = "\n".join(head + INPUTS + lines) + "\n"
    for c, r in (("\u2016", "||"), ("\u00d7", "x"), ("\u00a7", "s.")):
        text = text.replace(c, r)
    sys.stdout.write(text)
    if len(sys.argv) > 1:
        with open(sys.argv[1], "w", encoding="ascii", newline="\n") as fh:
            fh.write(text)


if __name__ == "__main__":
    main()
