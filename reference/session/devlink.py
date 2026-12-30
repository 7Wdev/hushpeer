"""Device-link handshake of M5a (docs/spec/M5a-devices-mailboxes.md §2.1-§2.7, wire §7.2-§7.3).

An independent Python reference, written from the spec only (clean room: nothing under crates/
read). It implements the link code, the handshake bound to the code's commitment, the 6-digit
short code typed on E with its try limit, the sealed phase, the state stream with its 64 KiB
padding, the history copy with acknowledgements, resume (th_hs kept apart from th), aborts and
the timeouts. Readings that the spec does not fix are marked `READING (Q-M5a-n)`; each is in
reference/QUESTIONS.md.

Primitives: prims.derive = BLAKE3 derive-key mode (context = the label, ASCII), prims.blake3,
BLAKE3 keyed mode (blake3.blake3(data, key=k)), X-Wing (prims.XWingKey / xw_encaps / xw_decaps),
ChaCha20-Poly1305 (prims.aead_seal / aead_open).
"""

import base64
import ipaddress

import blake3 as _b3

import prims

# --- labels (§7.6) ----------------------------------------------------------------------------
L_COMMIT = "hushpeer/v1/devlink/commit"
L_HELLO = "hushpeer/v1/devlink/hello"
L_KEY = "hushpeer/v1/devlink/key"
L_MAC_N = "hushpeer/v1/devlink/mac-n"
L_MAC_E = "hushpeer/v1/devlink/mac-e"
L_SEAL_EN = "hushpeer/v1/devlink/seal-en"
L_SEAL_NE = "hushpeer/v1/devlink/seal-ne"
L_SAS = "hushpeer/v1/devlink/sas"
L_RESUME = "hushpeer/v1/devlink/resume"
L_RESUME_ID = "hushpeer/v1/devlink/resume-id"
L_RESUME_NODE = "hushpeer/v1/devlink/resume-node"   # §2.7 (0379f98)
L_RESUME_KEY = "hushpeer/v1/devlink/resume-key"

# --- constants (§7.5) -----------------------------------------------------------------------------
MIN = 60_000
LINK_CODE_LIFETIME_MIN = 10
LINK_CONFIRM_TIMEOUT = 2 * MIN
LINK_TRANSFER_IDLE = 30_000
LINK_BAD_HELLO_MAX = 8
LINK_HELLO_RATE = 4          # per second per link
LINK_SAS_DIGITS = 6
LINK_DIGIT_TRIES = 3
LINK_OFFER_TIMEOUT = 20_000
HISTORY_RESUME = 5 * MIN
HISTORY_TXN_RECORDS = 500
HISTORY_AHEAD_MAX = 4 * 1024 * 1024
DEVLINK_SEALED_PLAIN_MAX = 60 * 1024
DEVLINK_SEALED_CT_MAX = DEVLINK_SEALED_PLAIN_MAX + 16
DEVLINK_STATE_PAD_STEP = 64 * 1024
DEVICE_LABEL_MAX = 32
SYNC_COUNTER_MAX = 1 << 63

# message types (§7.2)
HELLO, OFFER, ACCEPT, CONFIRM, ABORT, SEALED, RESUME_HELLO, RESUME_OFFER = range(1, 9)
BODY_LEN = {HELLO: 1265, OFFER: 2353, ACCEPT: 1153, CONFIRM: 33, ABORT: 2, RESUME_HELLO: 33, RESUME_OFFER: 17}
# inner types (§7.2)
I_ACCOUNT_HELLO, I_JOIN_ANSWER, I_DEVICE_OFFER, I_STATE, I_STORED, I_HISTORY, I_HISTORY_ACK, \
    I_RESUME, I_ABORT, I_HISTORY_SEEK, I_HISTORY_END = range(1, 12)
INNER_LEN = {I_ACCOUNT_HELLO: 132, I_JOIN_ANSWER: 35, I_DEVICE_OFFER: 10085, I_STORED: 33,
             I_HISTORY_ACK: 9, I_RESUME: 9, I_ABORT: 2, I_HISTORY_SEEK: 17, I_HISTORY_END: 9}
# abort reasons (§7.2)
DECLINED, WRONG_DIGITS, AUTH_REFUSED, TIMEOUT, TOO_MANY_DEVICES, BAD_ACCOUNT, BAD_RECORD, \
    CODE_SEEN_TWICE, BAD_COMMIT, BAD_MAC, CANCELLED, INTERNAL = range(1, 13)
REASON_NAME = {1: "Declined", 2: "WrongDigits", 3: "AuthRefused", 4: "Timeout", 5: "TooManyDevices",
               6: "BadAccount", 7: "BadRecord", 8: "CodeSeenTwice", 9: "BadCommit", 10: "BadMac",
               11: "Cancelled", 12: "Internal"}

DIR_EN, DIR_NE = 0x01, 0x02
VER = 0x03           # DEVLINK_VERSION 3 (M5c-layouts §6 and §7): message bodies, sealed AD, th_3', records
LINKCODE_VER = 0x01  # LinkCode keeps 0x01


class Abort(Exception):
    """Abort the session with a reason code (§2.6)."""

    def __init__(self, reason, note=""):
        super().__init__(f"{REASON_NAME.get(reason, reason)} {note}".strip())
        self.reason = reason


class Malformed(Exception):
    pass


def b3k(key, data):
    return _b3.blake3(data, key=key).digest()


def u8(x): return x.to_bytes(1, "big")
def u16(x): return x.to_bytes(2, "big")
def u32(x): return x.to_bytes(4, "big")
def u64(x): return x.to_bytes(8, "big")


def ct_eq(a, b):
    """Constant-time comparison (the reference only needs the result)."""
    import hmac
    return hmac.compare_digest(a, b)


# --- §2.1 the link code -------------------------------------------------------------------------

LAN4 = [ipaddress.ip_network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16",
                                          "169.254.0.0/16", "127.0.0.0/8")]
LAN6 = [ipaddress.ip_network(n) for n in ("fc00::/7", "::1/128")]


def commit_of(pk_e):
    """`commit = BLAKE3(DEVLINK_COMMIT ‖ pk_E)`: READING (Q-M5a-1): the label's ASCII bytes, no
    length prefix, as M1b's TH1 prefix."""
    return prims.blake3(L_COMMIT.encode("ascii") + pk_e)


def encode_link_code(commit, expires_min, hints):
    """hints: list of (family 4|6, address bytes, port)."""
    out = u8(LINKCODE_VER) + commit + u32(expires_min) + u8(len(hints))
    for fam, addr, port in hints:
        out += u8(fam) + addr + u16(port)
    return out


def link_code_text(code):
    return "hushpeer-link:" + base64.urlsafe_b64encode(code).rstrip(b"=").decode("ascii")


def parse_link_code_text(text):
    pre = "hushpeer-link:"
    if not text.startswith(pre):
        raise Malformed("prefix")
    s = text[len(pre):]
    if "=" in s or len(s) % 4 == 1:
        raise Malformed("base64url")
    raw = base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
    if base64.urlsafe_b64encode(raw).rstrip(b"=").decode() != s:
        raise Malformed("non-canonical base64url")
    return parse_link_code(raw)


def parse_link_code(raw):
    if len(raw) < 38 or raw[0] != LINKCODE_VER:
        raise Malformed("ver or length")
    commit, expires_min, count = raw[1:33], int.from_bytes(raw[33:37], "big"), raw[37]
    if not 1 <= count <= 4:
        raise Malformed("hint count")
    hints, o, seen6 = [], 38, False
    for _ in range(count):
        if o >= len(raw):
            raise Malformed("truncated")
        fam = raw[o]
        if fam == 4:
            n = 4
            if seen6:
                raise Malformed("IPv4 after IPv6")
        elif fam == 6:
            n = 16
            seen6 = True
        else:
            raise Malformed("family")
        if o + 1 + n + 2 > len(raw):
            raise Malformed("truncated")
        addr, port = raw[o + 1:o + 1 + n], int.from_bytes(raw[o + 1 + n:o + 3 + n], "big")
        if port == 0:
            raise Malformed("zero port")
        ip = ipaddress.ip_address(addr)
        nets = LAN4 if fam == 4 else LAN6
        if not any(ip in net for net in nets):
            raise Malformed("not a LAN address")
        if (fam, addr, port) in hints:
            raise Malformed("hint given twice")
        hints.append((fam, addr, port))
        o += 3 + n
    if o != len(raw):
        raise Malformed("trailing bytes")
    return commit, expires_min, hints


# --- §7.2 message encodings ---------------------------------------------------------------------

def enc(msg_type, body):
    """A message as the transcript takes it: `msg_type ‖ body`."""
    return u8(msg_type) + body


def check_body(msg_type, body):
    if msg_type == SEALED:
        if len(body) < 29 or body[0] != VER:
            raise Malformed("sealed size or ver")
        ctr, ln = int.from_bytes(body[1:9], "big"), int.from_bytes(body[9:13], "big")
        if ctr >= 1 << 32 or not 16 <= ln <= DEVLINK_SEALED_CT_MAX or ln != len(body) - 13:
            raise Malformed("sealed ctr or len")
        return
    if msg_type not in BODY_LEN:
        raise Malformed("unknown msg_type")
    if len(body) != BODY_LEN[msg_type] or body[0] != VER:
        raise Malformed("size or ver")
    if msg_type == ABORT and body[1] not in REASON_NAME:
        raise Malformed("abort reason")


def nonce(direction, ctr):
    return u8(direction) + bytes(3) + u64(ctr)


def ad(direction, ctr, th):
    return u8(VER) + u8(direction) + u64(ctr) + th


class SealState:
    """One sealed phase: two keys, two counters, one `th` for the associated data (§7.2)."""

    def __init__(self, k_en, k_ne, th):
        self.k = {DIR_EN: k_en, DIR_NE: k_ne}
        self.th = th
        self.next_send = {DIR_EN: 0, DIR_NE: 0}
        self.next_recv = {DIR_EN: 0, DIR_NE: 0}

    def seal(self, direction, plain, trace=None):
        assert len(plain) <= DEVLINK_SEALED_PLAIN_MAX
        ctr = self.next_send[direction]
        if ctr >= 1 << 32:
            raise Abort(INTERNAL, "counter exhausted")
        self.next_send[direction] += 1
        ct = prims.aead_seal(self.k[direction], nonce(direction, ctr), ad(direction, ctr, self.th), plain)
        body = u8(VER) + u64(ctr) + u32(len(ct)) + ct
        if trace is not None:
            trace.append(("sealed", direction, ctr, nonce(direction, ctr), ad(direction, ctr, self.th), plain, body))
        return body

    def open(self, direction, body):
        check_body(SEALED, body)
        ctr = int.from_bytes(body[1:9], "big")
        if ctr != self.next_recv[direction]:
            raise Abort(BAD_MAC, "counter not the next one")      # ruling on Q-M5a-9
        try:
            plain = prims.aead_open(self.k[direction], nonce(direction, ctr), ad(direction, ctr, self.th), body[13:])
        except prims.AeadFail:
            raise Abort(BAD_MAC, "sealed message does not open")  # ruling on Q-M5a-9
        self.next_recv[direction] += 1
        if len(plain) < 1:
            raise Abort(BAD_RECORD, "empty plaintext")
        t = plain[0]
        if t in INNER_LEN and len(plain) != INNER_LEN[t]:
            raise Abort(BAD_RECORD, "inner size")
        if t not in INNER_LEN and t not in (I_STATE, I_HISTORY):
            raise Abort(BAD_RECORD, "unknown inner type")
        return plain


# --- §7.3 records ---------------------------------------------------------------------------------

def record(kind, body):
    return u8(kind) + u8(VER) + u32(len(body)) + body


def records_messages(inner_type, recs, split_after=None):
    """Pack encoded records into `StateRecords` / `HistoryRecords` plaintexts, greedily, each at
    most DEVLINK_SEALED_PLAIN_MAX. READING (Q-M5a-5): the packing is not specified; this packs
    records in order into as few messages as fit. `split_after` (a test knob, default None) ends
    a message right after a record of that kind."""
    msgs, cur = [], []
    size = 3
    for r in recs:
        assert 3 + len(r) <= DEVLINK_SEALED_PLAIN_MAX, "record too large for one message"
        if cur and size + len(r) > DEVLINK_SEALED_PLAIN_MAX:
            msgs.append(u8(inner_type) + u16(len(cur)) + b"".join(cur))
            cur, size = [], 3
        cur.append(r)
        size += len(r)
        if split_after is not None and r[0] == split_after:
            msgs.append(u8(inner_type) + u16(len(cur)) + b"".join(cur))
            cur, size = [], 3
    if cur:
        msgs.append(u8(inner_type) + u16(len(cur)) + b"".join(cur))
    return msgs


def parse_records(plain):
    if len(plain) < 3:
        raise Abort(BAD_RECORD, "short records message")
    count = int.from_bytes(plain[1:3], "big")
    if count < 1:
        raise Abort(BAD_RECORD, "count 0")
    out, o = [], 3
    for _ in range(count):
        if o + 6 > len(plain):
            raise Abort(BAD_RECORD, "truncated record")
        kind, ver, ln = plain[o], plain[o + 1], int.from_bytes(plain[o + 2:o + 6], "big")
        if ver != VER or o + 6 + ln > len(plain):
            raise Abort(BAD_RECORD, "record ver or len")
        out.append(plain[o:o + 6 + ln])
        o += 6 + ln
    if o != len(plain):
        raise Abort(BAD_RECORD, "trailing bytes")
    return out


REC_OWN_MANIFEST, REC_OWN_PREKEY, REC_LINKED_BY = 2, 3, 23
REC_SYNC_LWW = 18
REC_SYNC_GONE = 22
REC_OP = 24          # M5c-layouts §6: one sync op as encoded in §4, header included
K_BLOCK, K_UNBLOCK = 5, 6
SYNC_LWW_KEY_MAX = 56
SYNC_GONE_KINDS = (4, 5, 6, 11)
# M5c-layouts §6: SyncLww has no rows of the kinds that go as Op records; Answered (25) is not one
# of them, so its row stays (orch, 2026-12-30)
LWW_KINDS = (set(range(1, 21)) - {K_BLOCK}) | {25}


def op_record_kinds():
    import sync_wire as W
    return {5, 23, 24, 26, 27, 29, 31} | ({28} if W.HEARD_AHEAD else set())


def encode_sync_lww(kind, key, counter, device_id, tombstone_until_ms, undoes=None):
    """§7.3 row 18, DEVLINK_VERSION 3: kind (1) ‖ key_len (1) ‖ key ‖ counter (8) ‖ device_id (16) ‖
    tombstone_until_ms (8) ‖ undoes (24). `undoes` = counter (8, BE) ‖ device_id (16) is the Block an
    Unblock (kind 6) names, all zeros for every other kind. blocked_ms and source are gone with the
    Block rows (M5c-layouts §6)."""
    u = bytes(24) if undoes is None else u64(undoes[0]) + undoes[1]
    return u8(kind) + u8(len(key)) + key + u64(counter) + device_id + u64(tombstone_until_ms) + u


def parse_sync_lww(body):
    """Checks a SyncLww body (§7.3 row 18, 59-114 B); a malformed one aborts the link with BadRecord.
    The op kind is one of LWW_KINDS; key_len 1..=SYNC_LWW_KEY_MAX (56, Q-S17)."""
    if len(body) < 2:
        raise Abort(BAD_RECORD, "SyncLww short")
    kind, kl = body[0], body[1]
    if kind not in LWW_KINDS:
        raise Abort(BAD_RECORD, "SyncLww kind")
    if not 1 <= kl <= SYNC_LWW_KEY_MAX:
        raise Abort(BAD_RECORD, "SyncLww key_len")
    if len(body) != 2 + kl + 8 + 16 + 8 + 24:
        raise Abort(BAD_RECORD, "SyncLww length")
    o = 2 + kl
    key = body[2:o]
    counter = int.from_bytes(body[o:o + 8], "big")
    dev = body[o + 8:o + 24]
    tomb = int.from_bytes(body[o + 24:o + 32], "big")
    u = body[o + 32:o + 56]
    if not 1 <= counter < SYNC_COUNTER_MAX:
        raise Abort(BAD_RECORD, "SyncLww counter")
    if dev == bytes(16):
        raise Abort(BAD_RECORD, "SyncLww device_id")
    if kind != K_UNBLOCK:
        if u != bytes(24):
            raise Abort(BAD_RECORD, "SyncLww undoes not zero on a kind other than 6")
        undoes = None
    else:
        if u == bytes(24):
            raise Abort(BAD_RECORD, "SyncLww undoes zero on kind 6")
        uc, ud = int.from_bytes(u[:8], "big"), u[8:]
        if not 1 <= uc < SYNC_COUNTER_MAX:
            raise Abort(BAD_RECORD, "SyncLww undoes counter")
        if ud == bytes(16):
            raise Abort(BAD_RECORD, "SyncLww undoes device_id")
        undoes = (uc, ud)
    return kind, key, counter, dev, tomb, undoes


def op_key(kind, op):
    """The key of an op of an Op record (M5c-layouts §4), for the order of the records."""
    b, dev, counter = op[30:], op[10:26], op[2:10]
    if kind == 5:
        return b[:32] + counter + dev                 # as before: account ‖ counter ‖ device_id
    if kind == 23:
        return b[:41] + b[41:56]                      # account ‖ at_ms ‖ way ‖ by[..15]
    if kind == 24:
        return b[:48]
    if kind == 26:
        return b[:4]
    if kind == 27:
        return b
    if kind == 28:
        return b[:25] + dev
    if kind == 29:
        return bytes(1)
    if kind == 31:
        return b[:40] + b[44:45]                      # account ‖ s_id ‖ state
    raise ValueError(kind)


def parse_op_record(body):
    """An Op record (24): the header as M5a §7.4 (SYNC_VERSION 3), a kind that goes this way, and a
    body that M5c-layouts §4's decoder takes. Returns (kind, key)."""
    import sync_wire as W
    sys_path_blocking()
    import layout_vectors as LV
    try:
        kind, counter, dev, b = W.parse_op_header(body)
    except W.WireError as e:
        raise Abort(BAD_RECORD, f"Op header: {e.code}")
    if kind not in op_record_kinds():
        raise Abort(BAD_RECORD, "Op kind")
    why = LV.check(kind, b)
    if why is not None:
        raise Abort(BAD_RECORD, f"Op body: {why}")
    return kind, op_key(kind, body)


def sys_path_blocking():
    import os
    import sys
    p = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "blocking")
    if p not in sys.path:
        sys.path.insert(0, p)


def encode_sync_gone(kind, key_hash, counter, device_id):
    """§7.3 row 22: kind (1: 4, 5, 6 or 11) ‖ key_hash (8) ‖ counter (8) ‖ device_id (16), 33 B."""
    return u8(kind) + key_hash + u64(counter) + device_id


def parse_sync_gone(body):
    if len(body) != 33:
        raise Abort(BAD_RECORD, "SyncGone length")
    kind, kh, counter, dev = body[0], body[1:9], int.from_bytes(body[9:17], "big"), body[17:33]
    if kind not in SYNC_GONE_KINDS:
        raise Abort(BAD_RECORD, "SyncGone kind")
    if not 1 <= counter < SYNC_COUNTER_MAX:
        raise Abort(BAD_RECORD, "SyncGone counter")
    if dev == bytes(16):
        raise Abort(BAD_RECORD, "SyncGone device_id")
    return kind, kh, counter, dev


def check_record_body(rec):
    """The body rules this reference checks on N: SyncLww and SyncGone (the rest are hp-identity's)."""
    if rec[0] == REC_SYNC_LWW:
        parse_sync_lww(rec[6:])
    elif rec[0] == REC_SYNC_GONE:
        parse_sync_gone(rec[6:])
    elif rec[0] == REC_OP:
        parse_op_record(rec[6:])


class StateOrder:
    """§7.3: the SyncGone rows come right after the SyncLww rows, sorted by kind, key_hash, counter,
    then device_id. The 33 B body is those fields in that order, big-endian, so the byte order is the
    sort order. READING (Q-M5a-32): strictly ascending (a repeated row is malformed); one unbroken run
    of SyncGone rows, which, when there are SyncLww rows, starts at the record after the last one; no
    SyncLww or SyncGone row after the run.
    DEVLINK_VERSION 3 (M5c-layouts §6): the Op records stand right behind SyncGone, strictly ascending
    by kind and key (orch, 2026-12-30). READING: one unbroken run, starting at the record after the
    last SyncGone row, or after the last SyncLww row if there is none; nothing of the three after it."""

    def __init__(self):
        self.prev, self.lww_seen, self.gone_body, self.gone_done = None, False, None, False
        self.op_last, self.op_done = None, False

    def feed(self, rec):
        kind = rec[0]
        if kind == REC_OP:
            if self.op_done or (self.op_last is None and (self.lww_seen or self.gone_body is not None)
                                and self.prev not in (REC_SYNC_LWW, REC_SYNC_GONE)):
                raise Abort(BAD_RECORD, "Op not right behind the SyncGone rows")
            if self.op_last is None and self.prev == REC_SYNC_LWW and self.gone_body is not None:
                raise Abort(BAD_RECORD, "Op not right behind the SyncGone rows")
            k = parse_op_record(rec[6:])
            if self.op_last is not None and k <= self.op_last:
                raise Abort(BAD_RECORD, "Op records not in ascending order")
            self.op_last = k
            self.prev = kind
            return
        if self.op_last is not None:
            self.op_done = True
            if kind in (REC_SYNC_LWW, REC_SYNC_GONE):
                raise Abort(BAD_RECORD, "SyncLww or SyncGone after the Op records")
        if kind == REC_SYNC_GONE:
            if self.gone_done or (self.lww_seen and self.gone_body is None and self.prev != REC_SYNC_LWW):
                raise Abort(BAD_RECORD, "SyncGone not right after the SyncLww rows")
            if self.gone_body is not None and rec[6:] <= self.gone_body:
                raise Abort(BAD_RECORD, "SyncGone rows not in ascending order")
            self.gone_body = rec[6:]
        else:
            if self.gone_body is not None:
                self.gone_done = True
            if kind == REC_SYNC_LWW:
                if self.gone_body is not None:
                    raise Abort(BAD_RECORD, "SyncLww after the SyncGone rows")
                self.lww_seen = True
        self.prev = kind


def with_linked_by(recs, device_id):
    """E's writer: `LinkedBy` (§7.3 kind 23, body = E's own device_id, 16 B) right after
    `OwnManifest`, before the first `OwnPrekey` (the stream goes in the order of the table)."""
    out, done = [], False
    for r in recs:
        out.append(r)
        if r[0] == REC_OWN_MANIFEST and not done:
            out.append(record(REC_LINKED_BY, device_id))
            done = True
    assert done, "a device-link state stream has an OwnManifest"
    return out


class LinkedByRule:
    """N's check of `LinkedBy` (orch, 2026-12-21): exactly once, the very next record after
    `OwnManifest`; a device of that manifest and not N. Missing, twice, elsewhere, zero, N's own id
    or not in the manifest: BadRecord. `manifest_devices` is the new manifest's device list, an
    input here, since the reference's OwnManifest body is synthetic (Rust reads the real one)."""

    def __init__(self, manifest_devices, n_device):
        self.devices, self.n = set(manifest_devices), n_device
        self.prev, self.linked_by = None, None

    def feed(self, rec):
        kind = rec[0]
        if kind == REC_LINKED_BY:
            body = rec[6:]
            if self.linked_by is not None:
                raise Abort(BAD_RECORD, "LinkedBy twice")
            if self.prev != REC_OWN_MANIFEST:
                raise Abort(BAD_RECORD, "LinkedBy not right after OwnManifest")
            if len(body) != 16:
                raise Abort(BAD_RECORD, "LinkedBy length")
            if body == bytes(16):
                raise Abort(BAD_RECORD, "LinkedBy zero")
            if body == self.n:
                raise Abort(BAD_RECORD, "LinkedBy names N")
            if body not in self.devices:
                raise Abort(BAD_RECORD, "LinkedBy not a device of the manifest")
            self.linked_by = body
        elif self.prev == REC_OWN_MANIFEST:
            raise Abort(BAD_RECORD, "LinkedBy missing after OwnManifest")
        elif kind in (REC_OWN_PREKEY, STATE_END) and self.linked_by is None:
            raise Abort(BAD_RECORD, "LinkedBy missing")
        self.prev = kind


STATE_END, STATE_PADDING = 21, 0xFF


def pad_state_stream(recs_before_padding):
    """Insert `Padding` before `End` so that the stream reaches a multiple of 64 KiB, and append
    `End { count, hash }`. READING (Q-M5a-4): "total length" is the sum of the record encodings
    (`kind ‖ ver ‖ len ‖ body`), End included. READING (Q-M5a-4b): if the gap is under one record
    header (6 B) the stream grows by one more step; padding larger than one message holds is
    split into several `Padding` records. READING (Q-M5a-3): `End.count` counts every record
    before `End`, the padding records included."""
    end_len = 6 + 36
    total = sum(len(r) for r in recs_before_padding) + end_len
    gap = (-total) % DEVLINK_STATE_PAD_STEP
    if 0 < gap < 6:
        gap += DEVLINK_STATE_PAD_STEP
    pads = []
    max_rec = DEVLINK_SEALED_PLAIN_MAX - 3          # one Padding record per StateRecords message at most
    while gap > 0:
        take = min(gap, max_rec)
        if 0 < gap - take < 6:                       # leave a remainder that fits a record header
            take = gap - 6
        pads.append(record(STATE_PADDING, bytes(take - 6)))
        gap -= take
    before = recs_before_padding + pads
    h = prims.blake3(b"".join(before))
    end = record(STATE_END, u32(len(before)) + h)
    stream = before + [end]
    assert sum(len(r) for r in stream) % DEVLINK_STATE_PAD_STEP == 0
    return stream, h


# --- §2.3 the handshake -----------------------------------------------------------------------------

def hello_key(commit):
    return prims.derive(L_HELLO, commit, 32)


def sas_digits(prk):
    """`derive_key(DEVLINK_SAS, prk)` read as a big-endian u64, modulo 10^6, 6 digits. The first
    8 bytes of a longer output are the same (BLAKE3's XOF), so the output length does not
    matter."""
    v = int.from_bytes(prims.derive(L_SAS, prk, 8), "big") % 10 ** LINK_SAS_DIGITS
    return f"{v:0{LINK_SAS_DIGITS}d}"


def derive_after_confirm(prk, th_hs):
    return {
        "k_EN": prims.derive(L_SEAL_EN, prk, 32),
        "k_NE": prims.derive(L_SEAL_NE, prk, 32),
        "resume_secret": prims.derive(L_RESUME, prk, 32),
        "sas": sas_digits(prk),
        "th_hs": th_hs,
    }


def resume_id(resume_secret, nonce_n2):
    return b3k(prims.derive(L_RESUME_ID, resume_secret, 32), nonce_n2)[:16]


def resume_keys(resume_secret, nonce_n2, nonce_e2):
    prk2 = prims.derive(L_RESUME_KEY, resume_secret + nonce_n2 + nonce_e2, 32)
    return prims.derive(L_SEAL_EN, prk2, 32), prims.derive(L_SEAL_NE, prk2, 32), prk2


def th_resume(th_hs, resume_hello_body, resume_offer_body):
    """`th_r = BLAKE3(th_hs ‖ ResumeHello ‖ ResumeOffer)`. READING (Q-M5a-7): each message as the
    transcript takes it, `msg_type ‖ body`; and always from th_hs, never from an earlier th_r."""
    return prims.blake3(th_hs + enc(RESUME_HELLO, resume_hello_body) + enc(RESUME_OFFER, resume_offer_body))


def resume_node(dik_seed_e, resume_secret):
    """§2.7 (0379f98): E's LAN identity after a restart. Seed = derive_key(DEVLINK_RESUME_NODE,
    dik_seed_E ‖ resume_secret); READING (Q-M5a-35): the node id is the Ed25519 public key of that
    seed as an RFC 8032 secret key, as M3 §2.3 makes a node id an Ed25519 public key.
    Returns (seed, node_id)."""
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives import serialization
    assert len(dik_seed_e) == 32 and len(resume_secret) == 32
    seed = prims.derive(L_RESUME_NODE, dik_seed_e + resume_secret, 32)
    pk = Ed25519PrivateKey.from_private_bytes(seed).public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    return seed, pk
