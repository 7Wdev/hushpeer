"""Rejection and rule tests for the M5a §4.4 sync reference. Usage: python sync_tests.py"""

import sync_wire as W
from sync_sm import Device

fails = 0


def check(name, ok):
    global fails
    print(("ok   " if ok else "FAIL ") + name)
    fails += 0 if ok else 1


def err(f, *a):
    try:
        f(*a)
        return None
    except (W.WireError, W.JoinError, W.CorruptStore, ValueError) as e:
        return getattr(e, "code", None) or getattr(e, "what", None) or type(e).__name__


shk = W.sync_hash_key(bytes(range(32)))
dev = bytes([0xA1]) + bytes(15)
E = lambda i, c=1, d=dev: W.entry(i.to_bytes(8, "big"), c, d)       # noqa: E731

# --- key hash --------------------------------------------------------------------------------------
check("kinds 12, 19, 20 are never hashed", all(err(W.key_hash, shk, k, bytes(16)) for k in (12, 19, 20)))
check("a key of the wrong length is refused", err(W.key_hash, shk, 1, bytes(31)) is not None)
check("one key, two kinds: different hashes", W.key_hash(shk, 1, bytes(32)) != W.key_hash(shk, 3, bytes(32)))
check("ContactPrekey key is account_id || device_id", W.key_bytes(2, bytes(32), dev) == bytes(32) + dev)
check("InvitePrekey key is invite_tag || prekey_id (4, BE)", W.key_bytes(10, bytes(8), 258)[-4:] == b"\0\0\x01\x02")

# --- digest ----------------------------------------------------------------------------------------
ds = {k: bytes([k]) * 16 for k in W.DIGEST_KINDS}
body = W.encode_digest_body(ds)
check("SyncDigest body is 290 B", len(body) == 290)
check("SyncDigest as a SyncOp is 320 B", len(W.encode_op(21, 1, dev, body)) == 320)
check("digest round trip", W.parse_digest_body(body) == ds)
check("count 16: OutOfRange(SyncLen)", err(W.parse_digest_body, b"\x10" + body[1:]) == "OutOfRange(SyncLen)")
swapped = body[:1] + body[18:35] + body[1:18] + body[35:]
check("swapped kinds: OutOfRange(SyncKind)", err(W.parse_digest_body, swapped) == "OutOfRange(SyncKind)")
rep12 = body[:1 + 17 * 11] + b"\x0c" + body[1 + 17 * 11 + 1:]
check("kind 12 in a digest: OutOfRange(SyncKind)", err(W.parse_digest_body, rep12) == "OutOfRange(SyncKind)")
check("short digest: Truncated", err(W.parse_digest_body, body[:-1]) == "Truncated")
check("extra byte: TrailingBytes", err(W.parse_digest_body, body + b"\0") == "TrailingBytes")
check("empty digests differ per kind", len({W.digest(k, []) for k in W.DIGEST_KINDS}) == 17)

# --- list ------------------------------------------------------------------------------------------
ents = [E(i) for i in range(1, 4)]
pg = W.encode_list_pages(3, ents)[0]
check("a 3-entry page is padded to 64 entries", len(pg) == 5 + 64 * 32)
check("list round trip", W.parse_list_body(pg) == (3, 0, 1, ents))
empty = W.encode_list_pages(18, [])[0]
check("an empty list is one page of 0, padded to 64 entries", empty[:5] == bytes([18, 0, 1, 0, 0]) and len(empty) == 5 + 2048)
e7 = W.entry_aks(bytes(8), 1, 1, dev)
p7 = W.encode_list_pages(7, [e7])[0]
check("kind 7 is unpadded: 45 B, 75 B as a SyncOp", len(p7) == 45 and len(W.encode_op(22, 1, dev, p7)) == 75)
full = W.encode_list_pages(14, [E(i) for i in range(1, 1985)])
check("1984 entries: one full page, no padding", len(full) == 1 and len(full[0]) == 5 + 1984 * 32)
check("a full page fits one content payload", len(W.encode_op(22, 1, dev, full[0])) <= 65_535)
two = W.encode_list_pages(14, [E(i) for i in range(1, 1986)])
check("1985 entries: two pages, the second padded to 64", len(two) == 2 and len(two[1]) == 5 + 64 * 32)


def mut(b, i, v):
    return b[:i] + bytes([v]) + b[i + 1:]


check("kind 12 list: OutOfRange(SyncKind)", err(W.parse_list_body, mut(pg, 0, 12)) == "OutOfRange(SyncKind)")
check("pages 0: OutOfRange(SyncListPage)", err(W.parse_list_body, mut(pg, 2, 0)) == "OutOfRange(SyncListPage)")
check("page >= pages: OutOfRange(SyncListPage)", err(W.parse_list_body, mut(pg, 1, 1)) == "OutOfRange(SyncListPage)")
check("n above the page size: OutOfRange(SyncLen)",
      err(W.parse_list_body, pg[:3] + (1985).to_bytes(2, "big") + pg[5:]) == "OutOfRange(SyncLen)")
check("kind 7 with n 2: OutOfRange(SyncLen)", err(W.parse_list_body, p7[:3] + b"\0\x02" + p7[5:]) == "OutOfRange(SyncLen)")
check("a non-last page not full: OutOfRange(SyncListPage)",
      err(W.parse_list_body, mut(pg, 2, 2)) == "OutOfRange(SyncListPage)")
last_empty = bytes([14, 1, 2, 0, 0]) + bytes(64 * 32)
check("the last of several pages empty: OutOfRange(SyncListPage)",
      err(W.parse_list_body, last_empty) == "OutOfRange(SyncListPage)")
check("fewer entry bytes than n: Truncated", err(W.parse_list_body, pg[:5 + 2 * 32]) == "Truncated")
check("counter 0: OutOfRange(SyncCounter)",
      err(W.parse_list_body, W.encode_list_pages(3, [W.entry(bytes(8), 1, dev)])[0][:13] + bytes(8)
          + W.encode_list_pages(3, [W.entry(bytes(8), 1, dev)])[0][21:]) == "OutOfRange(SyncCounter)")
big_c = W.u8(3) + b"\0\x01\0\x01" + bytes(8) + W.u64(W.SYNC_COUNTER_MAX) + dev + bytes(63 * 32)
check("counter SYNC_COUNTER_MAX: OutOfRange(SyncCounter)", err(W.parse_list_body, big_c) == "OutOfRange(SyncCounter)")
check("kind 7 version 0: OutOfRange(SyncListEntry)",
      err(W.parse_list_body, p7[:5] + bytes(8) + bytes(8) + W.u64(1) + dev) == "OutOfRange(SyncListEntry)")
zero_dev = W.u8(3) + b"\0\x01\0\x01" + bytes(8) + W.u64(1) + bytes(16) + bytes(63 * 32)
check("zero device_id: OutOfRange(Device)", err(W.parse_list_body, zero_dev) == "OutOfRange(Device)")
rep = W.u8(3) + b"\0\x01\0\x02" + E(1) + E(1) + bytes(62 * 32)
check("an exact repeat: OutOfRange(SyncListOrder)", err(W.parse_list_body, rep) == "OutOfRange(SyncListOrder)")
dn = W.u8(3) + b"\0\x01\0\x02" + E(2) + E(1) + bytes(62 * 32)
check("descending entries: OutOfRange(SyncListOrder)", err(W.parse_list_body, dn) == "OutOfRange(SyncListOrder)")
check("a short pad: Truncated", err(W.parse_list_body, pg[:-1]) == "Truncated")
check("a long pad: TrailingBytes", err(W.parse_list_body, pg + b"\0") == "TrailingBytes")
check("a non-zero pad byte: OutOfRange(SyncListPad)", err(W.parse_list_body, pg[:-1] + b"\x01") == "OutOfRange(SyncListPad)")

# --- join ------------------------------------------------------------------------------------------
parsed = [W.parse_list_body(p) for p in two]
check("join in reverse order", W.join_pages(parsed[::-1])[1] == [E(i) for i in range(1, 1986)])
check("a missing page", err(W.join_pages, parsed[:1]) == "sync list pages")
check("a page twice", err(W.join_pages, parsed + parsed[1:]) == "sync list pages")
bad = (14, 1, 2, [E(5)])
check("entries out of order across pages", err(W.join_pages, [parsed[0], bad]) == "sync list order")
check("mixed kinds", err(W.join_pages, [parsed[0], (13, 1, 2, [E(5000)])]) == "sync list pages")

# --- store checks ----------------------------------------------------------------------------------
check("a second kind 7 entry: corrupt store", err(W.sort_entries, 7, [e7, W.entry_aks(bytes(8), 1, 2, dev)]) == "CorruptStore")
check("a zero counter row: corrupt store", err(W.sort_entries, 3, [W.entry(bytes(8), 0, dev)]) == "CorruptStore")
check("own exact repeats are kept once", W.sort_entries(3, [E(1), E(1)]) == [E(1)])

# --- SyncOp header ---------------------------------------------------------------------------------
op = W.encode_op(21, 5, dev, body)
check("SyncOp ver 0x01 is refused: UnknownVersion", err(W.parse_op_header, b"\x01" + op[1:]) == "UnknownVersion")
check("SyncOp len not the rest: OutOfRange(SyncLen)", err(W.parse_op_header, op + b"\0") == "OutOfRange(SyncLen)")

# --- device rules ----------------------------------------------------------------------------------
A, B, D = (bytes([0xA0 + i]) + bytes(15) for i in range(3))
acct, root = bytes([7]) * 32, bytes(range(32))
b = Device("B", B, acct, root, [A, B])
check("a device with clock 0 sends no digest", b.link_up(A, 0) == [])
a = Device("A", A, acct, root, [A, B, D])
a.make(18, A, "label", 0)
dig = a.link_up(B, 0)[-1][1][1]
check("a digest over a session with a device not in the manifest is dropped",
      b.recv(D, ("bytes", dig), 0) == [] and b.clock == 0)
check("a digest whose header names another device is dropped", b.recv(B, ("bytes", dig), 0) == [] and b.clock == 0)
far = W.encode_op(21, 2 + W.SYNC_COUNTER_JUMP, A, W.encode_digest_body(a.digests()))
check("a header counter past SYNC_COUNTER_JUMP is dropped; the clock does not move",
      b.recv(A, ("bytes", far), 0) == [] and b.clock == 0)
b.recv(A, ("bytes", dig), 0)
check("an accepted header moves the clock", b.clock == a.clock)
check("an op of a device in neither list is dropped",
      b.recv(A, ("op", 18, D, 3, bytes([0xEE]) * 16, "x"), 0) == [] and (18, D) not in b.lww)
check("a ContactUpdate for a missing contact leaves no row",
      b.recv(A, ("op", 3, bytes([9]) * 32, 4, A, "nick"), 0) == [] and (3, bytes([9]) * 32) not in b.lww)
b.recv(A, ("op", 5, bytes([9]) * 32, 5, A, "block"), 0)
b.recv(A, ("op", 6, bytes([9]) * 32, 6, A, (4, A)), 0)
check("an Unblock naming another Block undoes nothing", b.blocked(bytes([9]) * 32))
b.recv(A, ("op", 6, bytes([9]) * 32, 7, A, (5, A)), 0)
check("an Unblock naming the newest Block undoes it", not b.blocked(bytes([9]) * 32))

# orphan rule (orch ruling 2026-12-17): a removal with no kind 1 (8) row left deletes kinds 2, 3 (9, 10)
c = Device("C", B, acct, root, [A, B])
cx = bytes([5]) * 32
c.recv(A, ("op", 1, cx, 1, A, "add"), 0)
c.recv(B, ("op", 3, cx, 3, B, "nick"), 0)
c.recv(B, ("op", 2, cx + A, 4, B, "prekey"), 0)
c.recv(A, ("op", 4, cx, 3, A, "removed"), 0)
check("a removal with no ContactAdded left deletes newer kind 2 and 3 rows",
      (3, cx) not in c.lww and (2, cx + A) not in c.lww and (4, cx) in c.lww)
tag = bytes([6]) * 8
c.recv(A, ("op", 8, tag, 5, A, "invite"), 0)
c.recv(B, ("op", 9, tag, 7, B, "changed"), 0)
c.recv(B, ("op", 10, tag + bytes(4), 8, B, "prekey"), 0)
c.recv(A, ("op", 11, tag, 7, A, "revoked"), 0)
check("an InviteRevoked with no InviteCreated left deletes newer kind 9 and 10 rows",
      (9, tag) not in c.lww and (10, tag + bytes(4)) not in c.lww and (11, tag) in c.lww)

# ruling on Q-6d-3: an AksUpdate made by a revoked device is refused, even with no kind 7 row stored
R = bytes([0xD0]) * 16
r = Device("R", B, acct, root, [A, B], revoked=[R])
r.recv(A, ("op", 7, acct, 9, R, (9, 9, bytes([1]) * 318)), 0)
check("a revoked maker's AksUpdate is refused with no kind 7 row stored", (7, acct) not in r.lww)
r.recv(A, ("op", 7, acct, 10, A, (3, 5, bytes([2]) * 318)), 0)
check("a current maker's AksUpdate is then taken", r.lww[(7, acct)]["id"] == (10, A))
r.recv(A, ("op", 7, acct, 11, R, (9, 9, bytes([3]) * 318)), 0)
check("a revoked maker's AksUpdate does not replace a stored set", r.lww[(7, acct)]["id"] == (10, A))

print("FAILURES:", fails)
raise SystemExit(1 if fails else 0)
