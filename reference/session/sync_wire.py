"""M5a §4.4 lost-op repair, the pure byte layer: key bytes, key_hash, entries, digests, SyncDigest
(kind 21) and SyncList (kind 22) with paging, their parsers in the stated order, and the join.

Written from docs/spec/M5a-devices-mailboxes.md at 64d5ef8 (branch claude/m5a-spec-4.4), §4.4 and
§7.4-§7.7, only. Nothing here is random (§4.4).
"""

import os

import prims

# --- constants (§7.5) and labels (§7.6) ----------------------------------------------------------
L_SYNC_KEY_HASH = "hushpeer/v1/sync/key-hash"
L_SYNC_DIGEST = "hushpeer/v1/sync/digest"

SYNC_OP_VER = 0x03                  # M5c-layouts §4 and §7: SYNC_VERSION 3, the header stays; 1, 2 refused
SYNC_COUNTER_MAX = 1 << 63
SYNC_COUNTER_JUMP = 1 << 32
SYNC_KEY_HASH_LEN = 8
SYNC_DIGEST_LEN = 16
SYNC_LIST_MAX = 1984                # orch ruling (b), 2026-12-17: 31 × 64
SYNC_LIST_PAD = 64                  # entries; every list but kind 7 is padded to a multiple of this
SYNC_RESEND_MAX = 256
SYNC_TOMBSTONE_MS = 90 * 86_400_000
SYNC_DIGEST_EVERY_MS = 86_400_000
SYNC_DIGEST_GAP_MS = 3_600_000
CONTENT_MAX = 65_535

K_DIGEST, K_LIST = 21, 22
# M5c-layouts §4 (a65adaa8): "In the digest: all of the new ones", 23 to 29 and 31. HeardAhead (28)
# goes with RIDC (orch, 2026-12-30); HP_HEARD_AHEAD=1 keeps it, should the Stand-in object.
HEARD_AHEAD = os.environ.get("HP_HEARD_AHEAD") == "1"
M5C_KINDS = (23, 24, 25, 26, 27) + ((28,) if HEARD_AHEAD else ()) + (29, 31)
DIGEST_KINDS = tuple(list(range(1, 12)) + list(range(13, 19))) + M5C_KINDS   # 1-11, 13-18, M5c's
assert len(DIGEST_KINDS) == (25 if HEARD_AHEAD else 24)
NOT_HASHED = (12, 19, 20)
OP_KINDS = set(range(1, 23)) | set(M5C_KINDS)  # 30 is kept for piece 4
K_AKS = 7

# §4.4 key bytes, per kind
KEY_LEN = {1: 32, 3: 32, 4: 32, 5: 56, 6: 56, 2: 48, 7: 32, 8: 8, 9: 8, 11: 8, 10: 12, 13: 1, 14: 16,
           15: 1, 16: 32, 17: 32, 18: 16,
           # M5c-layouts §4: Came, Mark, Answered, LinkShared, DoorOpened, HeardAhead, DoorList, BlockedBy
           23: 56, 24: 48, 25: 32, 26: 4, 27: 40, 28: 41, 29: 1, 31: 41}
if not HEARD_AHEAD:
    del KEY_LEN[28]


class WireError(Exception):
    """A parse error, named as hp-wire names it: Truncated, TrailingBytes, UnknownVersion,
    OutOfRange(<what>)."""

    def __init__(self, code):
        super().__init__(code)
        self.code = code


class JoinError(Exception):
    """hp-identity's join refusal: InvalidInput("sync list pages") / ("sync list order")."""

    def __init__(self, what):
        super().__init__(what)
        self.what = what


class CorruptStore(Exception):
    pass


def u8(x): return x.to_bytes(1, "big")
def u16(x): return x.to_bytes(2, "big")
def u32(x): return x.to_bytes(4, "big")
def u64(x): return x.to_bytes(8, "big")
def be(b): return int.from_bytes(b, "big")


# --- key hash --------------------------------------------------------------------------------------

def sync_hash_key(root_seed):
    assert len(root_seed) == 32
    return prims.derive(L_SYNC_KEY_HASH, root_seed, 32)


def key_bytes(kind, *fields):
    """§4.4's table: the fields of the key, as in the op body, integers big-endian."""
    if kind == 2:
        account_id, device_id = fields
        k = account_id + device_id
    elif kind == 10:
        invite_tag, prekey_id = fields
        k = invite_tag + u32(prekey_id)
    elif kind in (5, 6):                     # Q-S17: account_id ‖ counter ‖ device_id of the Block
        account_id, counter, device_id = fields
        k = account_id + u64(counter) + device_id
    elif kind in (13, 15):
        (v,) = fields
        k = u8(v) if isinstance(v, int) else v
    elif kind == 23:                         # account ‖ at_ms ‖ way ‖ by[..15]
        account, at_ms, way, by = fields
        k = account + u64(at_ms) + u8(way) + by[:15]
    elif kind == 24:                         # account ‖ device_id
        account, device_id = fields
        k = account + device_id
    elif kind == 26:                         # number
        (number,) = fields
        k = u32(number)
    elif kind == 27:                         # the whole body: group ‖ at_ms
        group, at_ms = fields
        k = group + u64(at_ms)
    elif kind == 28:                         # kind ‖ counter ‖ device_id ‖ the maker's device_id
        k_, counter, device_id, maker = fields
        k = u8(k_) + u64(counter) + device_id + maker
    elif kind == 29:                         # one zero byte
        k = bytes(1)
    elif kind == 31:                         # account ‖ s_id ‖ state
        account, s_id, state = fields
        k = account + s_id + u8(state)
    else:
        (k,) = fields
    if kind not in KEY_LEN:
        raise ValueError(f"kind {kind} is never hashed")
    if len(k) != KEY_LEN[kind]:
        raise ValueError(f"kind {kind} key is {KEY_LEN[kind]} B, not {len(k)}")
    return k


def key_hash(shk, kind, key):
    if kind not in KEY_LEN:
        raise ValueError(f"kind {kind} is never hashed")
    if len(key) != KEY_LEN[kind]:
        raise ValueError("key length")
    return prims._blake3.blake3(u8(kind) + key, key=shk).digest()[:SYNC_KEY_HASH_LEN]


# --- entries ---------------------------------------------------------------------------------------

def entry(kh, counter, device_id):
    return kh + u64(counter) + device_id


def entry_aks(kh, manifest_version, aks_version, device_id):
    return kh + u64(manifest_version) + u64(aks_version) + device_id


def entry_len(kind):
    return 40 if kind == K_AKS else 32


def check_entry(kind, e):
    """The stored-row checks of §4.4 ('Every entry'); a break is a corrupt store."""
    if len(e) != entry_len(kind):
        raise CorruptStore("entry size")
    if kind == K_AKS:
        if not (1 <= be(e[8:16]) and 1 <= be(e[16:24])) or e[24:] == bytes(16):
            raise CorruptStore("kind 7 entry")
    else:
        c = be(e[8:16])
        if not (1 <= c < SYNC_COUNTER_MAX) or e[16:] == bytes(16):
            raise CorruptStore("entry")


def sort_entries(kind, entries):
    """One kind's entries, checked, sorted by their bytes ascending, exact repeats kept once."""
    out = sorted(set(entries))
    for e in out:
        check_entry(kind, e)
    if kind == K_AKS and len(out) > 1:
        raise CorruptStore("a second kind 7 entry")
    return out


# --- digest ----------------------------------------------------------------------------------------

def digest(kind, sorted_entries):
    return prims.derive(L_SYNC_DIGEST, u8(kind) + b"".join(sorted_entries), SYNC_DIGEST_LEN)


def encode_digest_body(digests):
    """digests: {kind: 16 B} for every digest kind."""
    assert sorted(digests) == list(DIGEST_KINDS)
    return u8(len(DIGEST_KINDS)) + b"".join(u8(k) + digests[k] for k in DIGEST_KINDS)


def parse_digest_body(b):
    if len(b) < 1:
        raise WireError("Truncated")
    if b[0] != len(DIGEST_KINDS):
        raise WireError("OutOfRange(SyncLen)")
    out, o = {}, 1
    for want in DIGEST_KINDS:
        if len(b) < o + 1:
            raise WireError("Truncated")
        if b[o] != want:
            raise WireError("OutOfRange(SyncKind)")
        if len(b) < o + 17:
            raise WireError("Truncated")
        out[want] = b[o + 1:o + 17]
        o += 17
    if len(b) != o:
        raise WireError("TrailingBytes")
    return out


# --- list ------------------------------------------------------------------------------------------

def page_size(kind):
    return 1 if kind == K_AKS else SYNC_LIST_MAX


def padded_count(kind, n):
    """Orch ruling (b): zero bytes after the n entries up to the next multiple of 64 entries (an
    empty list to 64 too); kind 7 is unpadded."""
    if kind == K_AKS:
        return n
    return max(1, -(-n // SYNC_LIST_PAD)) * SYNC_LIST_PAD


def encode_list_pages(kind, sorted_entries):
    """Every page of one kind's list (§4.4 'Pages')."""
    assert kind in DIGEST_KINDS
    m = page_size(kind)
    chunks = [sorted_entries[i:i + m] for i in range(0, len(sorted_entries), m)] or [[]]
    if len(chunks) > 255:
        raise ValueError("a list of more than 255 pages is never made")
    el = entry_len(kind)
    return [u8(kind) + u8(i) + u8(len(chunks)) + u16(len(c)) + b"".join(c)
            + bytes((padded_count(kind, len(c)) - len(c)) * el) for i, c in enumerate(chunks)]


def parse_list_body(b):
    """§4.4's parser, its checks in the stated order. Returns (kind, page, pages, entries)."""
    if len(b) < 5:
        raise WireError("Truncated")
    kind, page, pages, n = b[0], b[1], b[2], be(b[3:5])
    if kind not in DIGEST_KINDS:
        raise WireError("OutOfRange(SyncKind)")
    if pages == 0 or page >= pages:
        raise WireError("OutOfRange(SyncListPage)")
    m = page_size(kind)
    if n > m:
        raise WireError("OutOfRange(SyncLen)")
    last = page == pages - 1
    if (not last and n < m) or (last and pages > 1 and n == 0):
        raise WireError("OutOfRange(SyncListPage)")
    el = entry_len(kind)
    if len(b) - 5 < n * el:
        raise WireError("Truncated")
    entries, prev = [], None
    for i in range(n):
        e = b[5 + i * el:5 + (i + 1) * el]
        if kind == K_AKS:
            if be(e[8:16]) == 0 or be(e[16:24]) == 0:
                raise WireError("OutOfRange(SyncListEntry)")
            dev = e[24:]
        else:
            c = be(e[8:16])
            if c == 0 or c >= SYNC_COUNTER_MAX:
                raise WireError("OutOfRange(SyncCounter)")
            dev = e[16:]
        if dev == bytes(16):
            raise WireError("OutOfRange(Device)")
        if prev is not None and not e > prev:
            raise WireError("OutOfRange(SyncListOrder)")
        entries.append(e)
        prev = e
    # the padding (ruling b). READING (Q-S10): a short pad is Truncated, a long one TrailingBytes,
    # a non-zero pad byte OutOfRange(SyncListPad).
    want = 5 + padded_count(kind, n) * el
    if len(b) < want:
        raise WireError("Truncated")
    if any(b[5 + n * el:want]):
        raise WireError("OutOfRange(SyncListPad)")
    if len(b) != want:
        raise WireError("TrailingBytes")
    return kind, page, pages, entries


def join_pages(parsed):
    """hp-identity's join of one list's parsed pages, received in any order."""
    if not parsed:
        raise JoinError("sync list pages")
    kinds = {p[0] for p in parsed}
    totals = {p[2] for p in parsed}
    if len(kinds) != 1 or len(totals) != 1:
        raise JoinError("sync list pages")
    pages = totals.pop()
    nums = sorted(p[1] for p in parsed)
    if nums != list(range(pages)):
        raise JoinError("sync list pages")
    out = []
    for p in sorted(parsed, key=lambda p: p[1]):
        out.extend(p[3])
    for a, b in zip(out, out[1:]):
        if not b > a:
            raise JoinError("sync list order")
    return kinds.pop(), out


# --- SyncOp header (§7.4) ----------------------------------------------------------------------------

def encode_op(kind, counter, device_id, body):
    assert 1 <= counter < SYNC_COUNTER_MAX and device_id != bytes(16)
    out = u8(SYNC_OP_VER) + u8(kind) + u64(counter) + device_id + u32(len(body)) + body
    assert len(out) <= CONTENT_MAX
    return out


def parse_op_header(b):
    """The header checks of §7.4 that need no state; the body is returned unparsed."""
    if len(b) < 30:
        raise WireError("Truncated")
    if b[0] != SYNC_OP_VER:
        raise WireError("UnknownVersion")
    kind, counter, dev, ln = b[1], be(b[2:10]), b[10:26], be(b[26:30])
    if kind not in OP_KINDS:
        raise WireError("OutOfRange(SyncKind)")
    if not 1 <= counter < SYNC_COUNTER_MAX:
        raise WireError("OutOfRange(SyncCounter)")
    if dev == bytes(16):
        raise WireError("OutOfRange(Device)")
    if ln != len(b) - 30:
        raise WireError("OutOfRange(SyncLen)")
    return kind, counter, dev, b[30:]
