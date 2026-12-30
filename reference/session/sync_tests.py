"""Rejection and rule tests for the M5a §4.4 sync reference. Usage: python sync_tests.py"""

import sync_wire as W
from sync_sm import Device, block_key, key_op_id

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
NK = len(W.DIGEST_KINDS)                     # 24, or 25 with HeardAhead (M5c-layouts §4)
check(f"SyncDigest body is {1 + 17 * NK} B", len(body) == 1 + 17 * NK)
check(f"SyncDigest as a SyncOp is {31 + 17 * NK} B", len(W.encode_op(21, 1, dev, body)) == 31 + 17 * NK)
check("digest round trip", W.parse_digest_body(body) == ds)
check("count 16: OutOfRange(SyncLen)", err(W.parse_digest_body, b"\x10" + body[1:]) == "OutOfRange(SyncLen)")
swapped = body[:1] + body[18:35] + body[1:18] + body[35:]
check("swapped kinds: OutOfRange(SyncKind)", err(W.parse_digest_body, swapped) == "OutOfRange(SyncKind)")
rep12 = body[:1 + 17 * 11] + b"\x0c" + body[1 + 17 * 11 + 1:]
check("kind 12 in a digest: OutOfRange(SyncKind)", err(W.parse_digest_body, rep12) == "OutOfRange(SyncKind)")
check("short digest: Truncated", err(W.parse_digest_body, body[:-1]) == "Truncated")
check("extra byte: TrailingBytes", err(W.parse_digest_body, body + b"\0") == "TrailingBytes")
check("empty digests differ per kind", len({W.digest(k, []) for k in W.DIGEST_KINDS}) == NK)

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
check("SyncOp ver 0x02 is refused: UnknownVersion", err(W.parse_op_header, b"\x02" + op[1:]) == "UnknownVersion")
check("SyncOp kind 30 (kept for piece 4): OutOfRange(SyncKind)",
      err(W.parse_op_header, op[:1] + b"\x1e" + op[2:]) == "OutOfRange(SyncKind)")
check("SyncOp kind 28 only with HeardAhead", (err(W.parse_op_header, op[:1] + b"\x1c" + op[2:]) is None) == W.HEARD_AHEAD)
check("SyncOp kinds 23 to 27, 29 and 31 are taken", all(err(W.parse_op_header, op[:1] + bytes([k]) + op[2:]) is None
                                                         for k in (23, 24, 25, 26, 27, 29, 31)))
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
Y9 = bytes([9]) * 32
bk = lambda acc, c, d: block_key(acc, (c, d))          # noqa: E731
b.recv(A, ("op", 5, bk(Y9, 5, A), 5, A, "block"), 0)
b.recv(A, ("op", 6, bk(Y9, 4, A), 6, A, (4, A)), 0)
check("an Unblock naming another Block undoes nothing", b.blocked(Y9))
b.recv(A, ("op", 6, bk(Y9, 5, A), 7, A, (5, A)), 0)
check("an Unblock naming the Block undoes it", not b.blocked(Y9))

# Q-S17 (orch, 2026-12-17): one row per Block and per Unblock, both keyed by 56 B
check("kinds 5 and 6 have 56 B keys", W.KEY_LEN[5] == 56 and W.KEY_LEN[6] == 56)
q = Device("Q", B, acct, root, [A, B])
Y = bytes([0x59]) * 32
q.recv(A, ("op", 5, Y, 5, A, "block"), 0)
check("a Block with a 32 B key is dropped", not q.blocked(Y) and not q.lww)
q.recv(A, ("op", 5, bk(Y, 4, A), 5, A, "block"), 0)
check("a Block whose key does not carry its own id is dropped", not q.lww)
q.recv(A, ("op", 6, bk(Y, 4, A), 6, A, (3, A)), 0)
check("an Unblock whose key does not carry its undoes is dropped", not q.lww)
q.recv(A, ("op", 6, bk(Y, 0, A), 6, A, (0, A)), 0)
check("an Unblock naming counter 0 is dropped", not q.lww)
# the Cloud helper's case: device 1 (B here) blocks and unblocks; device 0 (A) blocks with a smaller id
q.recv(B, ("op", 5, bk(Y, 9, B), 9, B, "block (B)"), 0)
q.recv(B, ("op", 6, bk(Y, 9, B), 10, B, (9, B)), 0)
q.recv(A, ("op", 5, bk(Y, 8, A), 8, A, "block (A)"), 0)
check("an older Block (8, A) keeps Y blocked after (9, B) is undone", q.blocked(Y))
check("the live Block is the older one", q.live_blocks(Y) == [bk(Y, 8, A)])
q2 = Device("Q2", B, acct, root, [A, B])
q2.recv(B, ("op", 6, bk(Y, 9, B), 10, B, (9, B)), 0)
check("an Unblock before its Block: no row of kind 5, not blocked", not q2.blocked(Y) and (6, bk(Y, 9, B)) in q2.lww)
q2.recv(B, ("op", 5, bk(Y, 9, B), 9, B, "block (B)"), 0)
check("its Block arriving later is stored and stays undone", (5, bk(Y, 9, B)) in q2.lww and not q2.blocked(Y))
# one user unblock: one Unblock per live Block; blocked_ms and source from the newest live Block
u = Device("U", A, acct, root, [A, B])
u.recv(B, ("op", 5, bk(Y, 3, B), 3, B, "old block"), 0)
u.make(5, Y, "new block", 0)
check("block_info is the newest live Block's", u.block_info(Y) == "new block")
ops = u.unblock(Y, 0)
check("unblock makes one Unblock per live Block, each naming its Block",
      [o[5] for o in ops] == [key_op_id(k) for k in sorted([bk(Y, 3, B), bk(Y, u.clock - 2, A)])]
      and not u.blocked(Y) and u.block_info(Y) is None)
# the pair moves to sync_gone 90 days after its Unblock; a re-sent Block is dropped and the Unblock goes back
g = Device("G", A, acct, root, [A, B])
g.recv(B, ("op", 5, bk(Y, 3, B), 3, B, "block"), 0)
g.recv(B, ("op", 6, bk(Y, 3, B), 4, B, (3, B)), 0)
g.tick(W.SYNC_TOMBSTONE_MS - 1)
check("the pair is kept until 90 days after the Unblock", (5, bk(Y, 3, B)) in g.lww and (6, bk(Y, 3, B)) in g.lww)
g.tick(W.SYNC_TOMBSTONE_MS)
check("Q-S19: at 90 days the pair stays whole while B has not matched kind 6 since",
      (5, bk(Y, 3, B)) in g.lww and (6, bk(Y, 3, B)) in g.lww)
other = W.digest(6, [])
body = W.encode_digest_body({k: (other if k == 6 else v) for k, v in g.digests().items()})
g.recv(B, ("bytes", W.encode_op(21, 5, B, body)), W.SYNC_TOMBSTONE_MS + 1)
g.tick(W.SYNC_TOMBSTONE_MS + 1)
check("a digest from B with another kind 6 digest does not count", (6, bk(Y, 3, B)) in g.lww)
g.recv(B, ("bytes", W.encode_op(21, 6, B, W.encode_digest_body(g.digests()))), W.SYNC_TOMBSTONE_MS + 2)
g.tick(W.SYNC_TOMBSTONE_MS + 2)
check("after a matching kind 6 digest from B, both move to sync_gone", not g.lww and {x[0] for x in g.gone} == {5, 6})
# Q-S19 marks (the stand-in's revision): one per other device, cleared by a matching kind 6 digest
m = Device("M", A, acct, root, [A, B, D])
m.recv(B, ("op", 6, bk(Y, 3, B), 4, B, (3, B)), 0)
row = m.lww[(6, bk(Y, 3, B))]
check("a stored Unblock gets a mark for each other device in the manifest", row["marks"] == {B, D})
m.revoke(D)
check("a revoked device's marks are dropped", row["marks"] == {B})
E5 = bytes([0xE5]) * 16
m.add_device(E5)
check("a newly linked device gets a mark on every kind 6 row", row["marks"] == {B, E5})
m.recv(B, ("bytes", W.encode_op(21, 5, B, W.encode_digest_body(m.digests()))), 1)
check("a matching kind 6 digest clears that peer's marks only", row["marks"] == {E5})
m.tick(W.SYNC_TOMBSTONE_MS)
check("90 days over with a mark left: kept whole", (6, bk(Y, 3, B)) in m.lww)
m.add_device(bytes([0xE6]) * 16)
m.recv(E5, ("bytes", W.encode_op(21, 6, E5, W.encode_digest_body(m.digests()))), 2)
m.tick(W.SYNC_TOMBSTONE_MS)
check("a device linked later than the match still holds a mark", (6, bk(Y, 3, B)) in m.lww and row["marks"] == {bytes([0xE6]) * 16})
m.recv(bytes([0xE6]) * 16, ("bytes", W.encode_op(21, 7, bytes([0xE6]) * 16, W.encode_digest_body(m.digests()))), 3)
m.tick(W.SYNC_TOMBSTONE_MS)
check("a lone Unblock with no mark left and its 90 days over moves to sync_gone",
      not m.lww and {x[0] for x in m.gone} == {6})
# Q-S20 as changed: a Block arriving for a gone lone Unblock becomes a gone kind 5 row
check("before: the lone Unblock left no kind 5 gone row", {x[0] for x in m.gone} == {6})
m.recv(B, ("op", 5, bk(Y, 3, B), 3, B, "block"), 4)
check("a Block for a gone Unblock is stored as a gone kind 5 row, not as a live row",
      not m.lww and sorted(x[0] for x in m.gone) == [5, 6] and not m.blocked(Y))
held = Device("H", B, acct, root, [A, B])
held.gone = {(5, W.key_hash(held.shk, 5, bk(Y, 3, B)), 3, B), (6, W.key_hash(held.shk, 6, bk(Y, 3, B)), 4, B)}
check("its kind 5 digest then equals a device's that held the pair", m.digests()[5] == held.digests()[5])
n_before = len(m.gone)
m.recv(B, ("op", 5, bk(Y, 3, B), 3, B, "block"), 5)
check("a second copy adds nothing", len(m.gone) == n_before)
# a link (orch, 2026-12-17): E adds no mark for N on its kind 6 rows; N marks every other device but E
N0 = bytes([0xE7]) * 16
e = Device("E", A, acct, root, [A, B])
e.recv(B, ("op", 6, bk(Y, 3, B), 4, B, (3, B)), 0)
e.add_device(N0, linked_here=True)
check("E, linking N, adds no mark for N on its existing kind 6 rows", e.lww[(6, bk(Y, 3, B))]["marks"] == {B})
n = Device("N", N0, acct, root, [A, B, N0])
n.load_transfer({k: {"id": r["id"], "val": r["val"], "until": r["until"]} for k, r in e.lww.items()}, e.gone, A)
check("N marks every other device except E on the transferred kind 6 rows", n.lww[(6, bk(Y, 3, B))]["marks"] == {B})
e.recv(B, ("op", 6, bk(Y, 5, B), 6, B, (5, B)), 1)
check("a kind 6 row stored after the commit point gets a mark for N as usual",
      e.lww[(6, bk(Y, 5, B))]["marks"] == {B, N0})
c3 = Device("C3", B, acct, root, [A, B])
c3.recv(A, ("op", 6, bk(Y, 3, B), 4, B, (3, B)), 0)
c3.add_device(N0)
check("another own device that learns of N adds a mark for N", N0 in c3.lww[(6, bk(Y, 3, B))]["marks"])
# LinkedBy (orch, 2026-12-21; the stand-in's case a): three own devices with the same label; N marks the third
C9 = bytes([0xC9]) * 16
n3 = Device("N3", N0, acct, root, [A, C9, N0])
n3.load_transfer({k: {"id": r["id"], "val": r["val"], "until": r["until"]} for k, r in e.lww.items()}, e.gone, A)
check("three own devices: N marks the third device on each transferred kind 6 row, not E (LinkedBy)",
      all(r["marks"] == {C9} for (k, _), r in n3.lww.items() if k == 6))
d5_before = g.digests()[5]
back = g.recv(B, ("op", 5, bk(Y, 3, B), 3, B, "block"), W.SYNC_TOMBSTONE_MS)
check("a re-sent Block of a gone pair is dropped; the Unblock is sent back under its stored id",
      not g.blocked(Y) and back == [(B, ("op", 6, bk(Y, 3, B), 4, B, (3, B)))] and g.digests()[5] == d5_before)
check("only once per round", g.recv(B, ("op", 5, bk(Y, 3, B), 3, B, "block"), W.SYNC_TOMBSTONE_MS) == [])
check("a re-sent Unblock of a gone pair is dropped",
      g.recv(B, ("op", 6, bk(Y, 3, B), 4, B, (3, B)), W.SYNC_TOMBSTONE_MS) == [] and not g.lww)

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

# a block closes what was before it (§4.3, 2026-12-30)
P = bytes([7]) * 32
op1 = lambda n, d: ("op", 1, P, n, d, "add")
blk = ("op", 5, bk(P, 3, A), 3, A, "block")
unb = ("op", 6, bk(P, 3, A), 4, A, (3, A))
for name, ops in {"in their order": (blk, unb), "the Unblock first": (unb, blk), "the Unblock alone": (unb,)}.items():
    c = Device("C", B, acct, root, [A, B])
    c.recv(A, op1(1, A), 0)
    c.recv(B, ("op", 3, P, 2, B, "nick"), 0)
    for o in ops:
        c.recv(A, o, 0)
    check(f"an undone Block takes the contact from before it, {name}", P not in c.contacts and not c.blocked(P) and (1, P) not in c.lww and (3, P) not in c.lww)
    c.recv(A, op1(1, A), 0)
    check(f"a late ContactAdded from before it does nothing, {name}", P not in c.contacts and (1, P) not in c.lww)
    c.recv(A, op1(5, A), 0)
    check(f"one from after it counts, {name}", P in c.contacts and (1, P) in c.lww)
    c.recv(A, blk, 0)
    check(f"and the same Block again changes nothing, {name}", P in c.contacts and (1, P) in c.lww)
c = Device("C", B, acct, root, [A, B])
c.recv(A, op1(1, A), 0)
c.recv(A, blk, 0)
c.recv(A, op1(5, A), 0)
check("a ContactAdded during a Block has a row and no effect", P not in c.contacts and (1, P) in c.lww)
c.recv(A, unb, 0)
check("its row goes with the end of the Block, so the repair brings it again", (1, P) not in c.lww and P not in c.contacts)
c.recv(A, op1(5, A), 0)
check("and now it counts", P in c.contacts)
c = Device("C", B, acct, root, [A, B])
c.recv(A, op1(1, A), 0)
c.recv(A, ("op", 6, bk(P, 9, A), 4, A, (9, A)), 0)
check("an Unblock that names an id above its own closes nothing", P in c.contacts)

print("FAILURES:", fails)
raise SystemExit(1 if fails else 0)
