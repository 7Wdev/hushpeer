"""Rejection rules of the M5a device link (§2.1, §7.2): python devlink_tests.py"""

import devlink as D
import prims

fails = 0


def check(name, ok):
    global fails
    print(("ok   " if ok else "FAIL ") + name)
    fails += 0 if ok else 1


def rejects(raw):
    try:
        D.parse_link_code(raw)
        return False
    except D.Malformed:
        return True


commit = bytes(range(32))
v4 = (4, bytes([127, 0, 0, 1]), 47001)
v4b = (4, bytes([192, 168, 7, 9]), 47001)
v6 = (6, bytes(15) + b"\x01", 47001)
good = D.encode_link_code(commit, 29_433_340, [v4, v6])
check("a valid code parses and round-trips through the text form",
      D.parse_link_code_text(D.link_code_text(good)) == (commit, 29_433_340, [v4, v6]))
check("unknown ver", rejects(b"\x02" + good[1:]))
check("hint count 0", rejects(good[:37] + b"\x00"))
check("hint count 5", rejects(D.encode_link_code(commit, 1, [v4] * 5)))
check("family 5", rejects(good[:38] + b"\x05" + good[39:]))
check("zero port", rejects(D.encode_link_code(commit, 1, [(4, bytes([127, 0, 0, 1]), 0)])))
check("public IPv4 address", rejects(D.encode_link_code(commit, 1, [(4, bytes([198, 51, 100, 7]), 1)])))
check("CGNAT address (100.64/10)", rejects(D.encode_link_code(commit, 1, [(4, bytes([100, 64, 0, 1]), 1)])))
check("IPv6 link-local", rejects(D.encode_link_code(commit, 1, [(6, b"\xfe\x80" + bytes(13) + b"\x01", 1)])))
check("IPv4 after IPv6", rejects(D.encode_link_code(commit, 1, [v6, v4])))
check("a hint given twice", rejects(D.encode_link_code(commit, 1, [v4, v4])))
check("two different LAN hints are fine", not rejects(D.encode_link_code(commit, 1, [v4, v4b])))
check("trailing bytes", rejects(good + b"\x00"))
try:
    D.parse_link_code_text("hushpeer-link:" + D.link_code_text(good)[14:] + "=")
    check("padded base64url rejected", False)
except D.Malformed:
    check("padded base64url rejected", True)

# sealed phase
st_e = D.SealState(bytes(32), bytes([1]) * 32, bytes([2]) * 32)
st_n = D.SealState(bytes(32), bytes([1]) * 32, bytes([2]) * 32)
m0 = st_e.seal(D.DIR_EN, bytes([D.I_HISTORY_ACK]) + bytes(8))
m1 = st_e.seal(D.DIR_EN, bytes([D.I_HISTORY_ACK]) + bytes(8))
check("the next counter opens", st_n.open(D.DIR_EN, m0)[0] == D.I_HISTORY_ACK)
for name, msg in (("a replayed counter", m0),):
    try:
        st_n.open(D.DIR_EN, msg)
        check(f"{name} aborts", False)
    except D.Abort:
        check(f"{name} aborts", True)
st_g = D.SealState(bytes(32), bytes([1]) * 32, bytes([2]) * 32)
try:
    st_g.open(D.DIR_EN, m1)
    check("a gap (counter 1 first) aborts", False)
except D.Abort:
    check("a gap (counter 1 first) aborts", True)
st_w = D.SealState(bytes(32), bytes([1]) * 32, bytes([3]) * 32)
try:
    st_w.open(D.DIR_EN, m0)
    check("another th in the associated data does not open", False)
except D.Abort:
    check("another th in the associated data does not open", True)
bad_size = st_e.seal(D.DIR_EN, bytes([D.I_HISTORY_ACK]) + bytes(9))
st_x = D.SealState(bytes(32), bytes([1]) * 32, bytes([2]) * 32)
st_x.next_recv[D.DIR_EN] = 2
try:
    st_x.open(D.DIR_EN, bad_size)
    check("an inner message of the wrong size aborts", False)
except D.Abort:
    check("an inner message of the wrong size aborts", True)
for mt, body, name in ((D.HELLO, b"\x03" + bytes(100), "a Hello of the wrong size"),
                       (D.CONFIRM, b"\x01" + bytes(32), "ver 0x01 (retired; DEVLINK_VERSION is 0x03)"),
                       (D.CONFIRM, b"\x02" + bytes(32), "ver 0x02 (retired with M5c)"),
                       (D.CONFIRM, b"\x04" + bytes(32), "an unknown ver"),
                       (0x09, b"\x03", "an unknown msg_type"),
                       (D.ABORT, b"\x03\x0d", "an Abort reason 13")):
    try:
        D.check_body(mt, body)
        check(f"{name} is rejected", False)
    except D.Malformed:
        check(f"{name} is rejected", True)

# abort reasons (ruling on Q-M5a-9): BadMac for a wrong counter or a message that does not open
st_r = D.SealState(bytes(32), bytes([1]) * 32, bytes([2]) * 32)
try:
    st_r.open(D.DIR_EN, m1)
except D.Abort as a:
    check("a wrong counter aborts with BadMac", a.reason == D.BAD_MAC)
st_t = D.SealState(bytes(32), bytes([1]) * 32, bytes([9]) * 32)
try:
    st_t.open(D.DIR_EN, m0)
except D.Abort as a:
    check("a message that does not open aborts with BadMac", a.reason == D.BAD_MAC)
st_s = D.SealState(bytes(32), bytes([1]) * 32, bytes([2]) * 32)
st_s.next_recv[D.DIR_EN] = 2
try:
    st_s.open(D.DIR_EN, bad_size)
except D.Abort as a:
    check("a wrongly sized inner message aborts with BadRecord", a.reason == D.BAD_RECORD)
check("HistoryEnd is inner type 0x0B with 9 B of plaintext", D.I_HISTORY_END == 0x0B and D.INNER_LEN[0x0B] == 9)
check("records carry ver 0x03", D.record(1, b"x")[1] == 0x03)
check("the sealed AD starts with 0x03", D.ad(D.DIR_EN, 0, bytes(32))[0] == 0x03)
check("LinkCode stays ver 0x01", good[0] == 0x01)

# SyncLww (§7.3 row 18, DEVLINK_VERSION 3, 59-114 B): ... ‖ tombstone_until_ms ‖ undoes (24); no
# blocked_ms and source (M5c-layouts §6). Kinds 1-20 without 5, and 25 (orch, 2026-12-30)
X, DEV = bytes([0x58]) * 32, bytes([0xE0]) * 16
BK = X + D.u64(5) + DEV                               # Q-S17: a Block's key, 56 B
unb = D.encode_sync_lww(6, BK, 6, DEV, 0, (5, DEV))
pre = D.encode_sync_lww(2, X + DEV, 3, DEV, 0)
ans = D.encode_sync_lww(25, X, 7, DEV, 0)
check("a SyncLww body with a 56 B key is 114 B", len(unb) == 114)
check("a SyncLww body with a 1 B key is 59 B", len(D.encode_sync_lww(13, b"\x01", 1, DEV, 0)) == 59)
check("a ContactPrekey row (48 B key) is 106 B and parses", len(pre) == 106 and D.parse_sync_lww(pre)[1] == X + DEV)
check("an Unblock row parses and names its Block", D.parse_sync_lww(unb) == (6, BK, 6, DEV, 0, (5, DEV)))
check("undoes ends the body", unb[-24:] == D.u64(5) + DEV)
check("an Answered row (kind 25, the account) parses", D.parse_sync_lww(ans) == (25, X, 7, DEV, 0, None))


def lww_rejects(body, why):
    try:
        D.parse_sync_lww(body)
        check(f"SyncLww {why} is refused", False)
    except D.Abort as a:
        check(f"SyncLww {why} is refused with BadRecord", a.reason == D.BAD_RECORD)


lww_rejects(D.encode_sync_lww(5, BK, 5, DEV, 0), "of kind 5 (a Block goes as an Op record)")
for k in (23, 24, 26, 27, 28, 29, 31):
    lww_rejects(D.encode_sync_lww(k, X, 5, DEV, 0), f"of kind {k} (M5c's, as Op records)")
lww_rejects(unb[:-24] + bytes(24), "zero undoes on kind 6")
lww_rejects(D.encode_sync_lww(1, X, 5, DEV, 0)[:-1] + b"\x01", "one non-zero undoes byte on kind 1")
lww_rejects(unb[:-24] + D.u64(0) + DEV, "kind 6 undoes counter 0")
lww_rejects(unb[:-24] + D.u64(D.SYNC_COUNTER_MAX) + DEV, "kind 6 undoes counter SYNC_COUNTER_MAX")
lww_rejects(unb[:-24] + D.u64(2 ** 64 - 1) + DEV, "kind 6 undoes counter u64 max")
lww_rejects(unb[:-24] + D.u64(5) + bytes(16), "kind 6 undoes zero device")
check("kind 6 undoes counter SYNC_COUNTER_MAX - 1 is accepted",
      D.parse_sync_lww(unb[:-24] + D.u64(D.SYNC_COUNTER_MAX - 1) + DEV)[5] == (D.SYNC_COUNTER_MAX - 1, DEV))
lww_rejects(unb + bytes(9), "with blocked_ms and source (the version 2 layout)")
lww_rejects(unb[:-24], "without undoes (the 35-66 B layout)")
lww_rejects(unb + b"\x00", "with a trailing byte")
lww_rejects(D.encode_sync_lww(13, b"\x01", 0, DEV, 0), "counter 0")
lww_rejects(D.encode_sync_lww(13, b"\x01", D.SYNC_COUNTER_MAX, DEV, 0), "counter SYNC_COUNTER_MAX")
lww_rejects(D.encode_sync_lww(13, b"\x01", 5, bytes(16), 0), "zero device_id")
lww_rejects(D.encode_sync_lww(13, bytes(57), 5, DEV, 0), "key_len 57")
check("key_len 56 is accepted", D.parse_sync_lww(D.encode_sync_lww(1, bytes(56), 5, DEV, 0))[1] == bytes(56))
lww_rejects(b"\x01\x00" + bytes(56), "key_len 0")
lww_rejects(D.encode_sync_lww(21, X, 5, DEV, 0), "kind 21")
lww_rejects(D.encode_sync_lww(0, X, 5, DEV, 0), "kind 0")

# Op (record 24, M5c-layouts §6): one sync op with its header, of kind 5, 23, 24, 26, 27, 29 or 31
import devlink_vectors as DV  # noqa: E402
OPB = DV.block_op(X, 1_766_000_000_000, 1, bytes([0x53]) * 32, 5, DEV)
OPC = DV.came_op(X, 1_766_000_000_000 - 1000, 0x123, 4, DEV)


def op_rejects(body, why):
    try:
        D.parse_op_record(body)
        check(f"Op {why} is refused", False)
    except D.Abort as a:
        check(f"Op {why} is refused with BadRecord", a.reason == D.BAD_RECORD)


check("an Op record of a Block parses, keyed by account || counter || device_id",
      D.parse_op_record(OPB) == (5, X + D.u64(5) + DEV))
check("an Op record of a Came parses, keyed by account || at_ms || way || by[..15]",
      D.parse_op_record(OPC) == (23, OPC[30:86]))
op_rejects(b"\x02" + OPB[1:], "with SYNC_VERSION 2")
op_rejects(OPB[:1] + b"\x19" + OPB[2:], "of kind 25 (Answered stays in SyncLww)")
op_rejects(OPB[:1] + b"\x01" + OPB[2:], "of kind 1")
op_rejects(OPB[:1] + b"\x1c" + OPB[2:], "of kind 28 (HeardAhead is gone)") if not DV.W.HEARD_AHEAD else None
op_rejects(OPB[:30 + 42] + bytes(32) + OPB[30 + 74:], "of a Block with S zero")
op_rejects(OPB + b"\x00", "with a trailing byte")
op_rejects(OPB[:-1], "one byte short")

# SyncGone (§7.3 row 22, 33 B): kind (4, 5, 6, 11) ‖ key_hash (8) ‖ counter (8) ‖ device_id (16)
KH = bytes([0x4B]) * 8
g4 = D.encode_sync_gone(4, KH, 2, DEV)
check("a SyncGone body is 33 B and parses", len(g4) == 33 and D.parse_sync_gone(g4) == (4, KH, 2, DEV))
check("SyncGone kinds 5, 6 and 11 parse", all(D.parse_sync_gone(D.encode_sync_gone(k, KH, 2, DEV))[0] == k for k in (5, 6, 11)))


def gone_rejects(body, why):
    try:
        D.parse_sync_gone(body)
        check(f"SyncGone {why} is refused", False)
    except D.Abort as a:
        check(f"SyncGone {why} is refused with BadRecord", a.reason == D.BAD_RECORD)


for k in (1, 2, 3, 7, 8, 12, 21):
    gone_rejects(D.encode_sync_gone(k, KH, 2, DEV), f"kind {k}")
gone_rejects(D.encode_sync_gone(4, KH, 0, DEV), "counter 0")
gone_rejects(D.encode_sync_gone(4, KH, D.SYNC_COUNTER_MAX, DEV), "counter SYNC_COUNTER_MAX")
gone_rejects(D.encode_sync_gone(4, KH, 2, bytes(16)), "zero device_id")
gone_rejects(g4[:-1], "of 32 B")
gone_rejects(g4 + b"\x00", "of 34 B")
try:
    D.check_record_body(D.record(18, unb[:-24] + bytes(24)))
    check("N's state check refuses a bad SyncLww record", False)
except D.Abort as a:
    check("N's state check refuses a bad SyncLww record with BadRecord", a.reason == D.BAD_RECORD)
try:
    D.check_record_body(D.record(22, D.encode_sync_gone(1, KH, 2, DEV)))
    check("N's state check refuses a bad SyncGone record", False)
except D.Abort as a:
    check("N's state check refuses a bad SyncGone record with BadRecord", a.reason == D.BAD_RECORD)


# the order (§7.3): SyncGone rows right after the SyncLww rows, sorted by kind, key_hash, counter, device_id
def order_ok(recs):
    o = D.StateOrder()
    try:
        for r in recs:
            o.feed(r)
        return True
    except D.Abort as a:
        assert a.reason == D.BAD_RECORD
        return False


L = D.record(18, pre)
G = lambda k, kh, c, d=DEV: D.record(22, D.encode_sync_gone(k, kh, c, d))   # noqa: E731
OTHER, END = D.record(17, D.u64(7)), D.record(D.STATE_END, bytes(36))
check("SyncGone rows sorted right after the SyncLww rows are accepted",
      order_ok([OTHER, L, L, G(4, KH, 2), G(4, KH, 3), G(6, bytes(8), 1), END]))
check("sorted by kind first", not order_ok([L, G(6, bytes(8), 1), G(4, KH, 2)]))
check("then by key_hash", not order_ok([L, G(4, bytes([0x4C]) * 8, 1), G(4, KH, 9)]))
check("then by counter", not order_ok([L, G(4, KH, 3), G(4, KH, 2)]))
check("then by device_id", not order_ok([L, G(4, KH, 2, bytes([0xE1]) * 16), G(4, KH, 2, DEV)]))
check("a repeated SyncGone row is refused", not order_ok([L, G(4, KH, 2), G(4, KH, 2)]))
check("a record between the SyncLww and SyncGone rows is refused", not order_ok([L, OTHER, G(4, KH, 2)]))
check("a SyncLww row after the SyncGone rows is refused", not order_ok([L, G(4, KH, 2), L]))
check("a second run of SyncGone rows is refused", not order_ok([L, G(4, KH, 2), OTHER, G(5, KH, 2)]))
check("SyncGone rows with no SyncLww rows are accepted", order_ok([OTHER, G(4, KH, 2), G(5, KH, 2), END]))
OB, OC = D.record(24, OPB), D.record(24, OPC)
check("Op records right behind the SyncGone rows, by kind and key, are accepted",
      order_ok([OTHER, L, G(4, KH, 2), OB, OC, END]))
check("Op records right behind the SyncLww rows when there is no SyncGone row are accepted",
      order_ok([OTHER, L, OB, OC, END]))
check("Op records alone are accepted", order_ok([OTHER, OB, OC, END]))
check("Op records out of order are refused", not order_ok([L, G(4, KH, 2), OC, OB]))
check("a repeated Op record is refused", not order_ok([L, G(4, KH, 2), OB, OB]))
check("an Op record before the SyncGone rows is refused", not order_ok([L, OB, G(4, KH, 2)]))
check("a record between the SyncGone rows and the Op records is refused", not order_ok([L, G(4, KH, 2), OTHER, OB]))
check("a second run of Op records is refused", not order_ok([L, G(4, KH, 2), OB, OTHER, OC]))

# cross vectors from the Rust side's inputs (orch, 2026-12-18): bodies only. Version 3: the SyncLww
# bodies are the Rust side's version 2 bodies without their last 9 bytes (blocked_ms and source,
# zero there); the Block is an Op record now, for which the Rust side has no value yet
RUST_V2 = {
    "devrec_sync_lww_unblock": "06380a03fbf4ede6dfd0c9c2bbb4ada69f9089827b746d665f5049423b342d261f1000000000000000626a635c554e4738312a231c150e07fff00000000000000064625b544d463f3029221b140d06fef7e80000019c1c38a40c00000000000000626a635c554e4738312a231c150e07fff0000000000000000000",
    "devrec_sync_lww_prekey": "0230120b04fcf5eee7d8d1cac3bcb5aea798918a837c756e6758514a433c352e2718110a03fbf4ede6dfd0c9c2bbb4ada69f0000000000000065726b645d564f4039322b241d160f00f80000000000000000000000000000000000000000000000000000000000000000000000000000000000",
}
RUST_GONE = "067a736c655e5748410000000000000066827b746d665f5049423b342d261f1009"
cb = DV.cross_bodies()
for name, hx in RUST_V2.items():
    check(f"cross vector {name}: the Rust side's version 2 body without blocked_ms and source",
          hx.endswith("00" * 9) and cb[name][1].hex() == hx[:-18])
check("cross vector devrec_sync_gone: the body equals the Rust side's", cb["devrec_sync_gone"][1].hex() == RUST_GONE)
check("cross vector devrec_op_block: an Op record of kind 5 that parses", D.parse_op_record(cb["devrec_op_block"][1])[0] == 5)

# LinkedBy (§7.3 kind 23, orch 2026-12-21): E's device_id, the very next record after OwnManifest
from devlink_sm import E_DEVICE, N_DEVICE, pattern  # noqa: E402
C_DEVICE = pattern(0x0C, 16)
MAN = (E_DEVICE, C_DEVICE, N_DEVICE)
R1, R2, R3 = D.record(1, bytes(32)), D.record(2, bytes(100)), D.record(3, bytes(50))
LB = lambda d: D.record(23, d)                  # noqa: E731
END23 = D.record(D.STATE_END, bytes(36))


def lb_result(recs, manifest=MAN):
    rule = D.LinkedByRule(manifest, N_DEVICE)
    try:
        for r in recs:
            rule.feed(r)
        return rule.linked_by
    except D.Abort as a:
        assert a.reason == D.BAD_RECORD
        return str(a)


check("LinkedBy is kind 23, 16 B, framed 23, ver 0x03, len", LB(E_DEVICE) == b"\x17\x03" + D.u32(16) + E_DEVICE)
check("the writer puts LinkedBy right after OwnManifest, before the first OwnPrekey",
      [r[0] for r in D.with_linked_by([R1, R2, R3, R3], E_DEVICE)] == [1, 2, 23, 3, 3])
check("in place, naming E: accepted, and N learns E", lb_result([R1, R2, LB(E_DEVICE), R3, END23]) == E_DEVICE)
check("naming the third device of the manifest: accepted", lb_result([R1, R2, LB(C_DEVICE), R3, END23]) == C_DEVICE)
for name, recs, why in (
        ("missing (OwnPrekey right after OwnManifest)", [R1, R2, R3, END23], "missing after OwnManifest"),
        ("missing (the stream ends without one)", [R1, END23], "LinkedBy missing"),
        ("twice", [R1, R2, LB(E_DEVICE), LB(E_DEVICE), R3, END23], "twice"),
        ("in another place (after the first OwnPrekey)", [R1, R2, R3, LB(E_DEVICE), END23], "missing after OwnManifest"),
        ("in another place (before OwnManifest)", [R1, LB(E_DEVICE), R2, R3, END23], "not right after OwnManifest"),
        ("zero", [R1, R2, LB(bytes(16)), R3, END23], "zero"),
        ("N's own id", [R1, R2, LB(N_DEVICE), R3, END23], "names N"),
        ("not a device of the manifest", [R1, R2, LB(bytes([0x77]) * 16), R3, END23], "not a device of the manifest"),
        ("of 15 B", [R1, R2, D.record(23, E_DEVICE[:15]), R3, END23], "length"),
        ("of 17 B", [R1, R2, D.record(23, E_DEVICE + b"\x00"), R3, END23], "length")):
    res = lb_result(recs)
    check(f"LinkedBy {name}: BadRecord ({why})",
          isinstance(res, str) and res.startswith("BadRecord") and why in res)
res = lb_result([R1, R2, LB(E_DEVICE), R3, END23], manifest=(C_DEVICE, N_DEVICE))
check("LinkedBy naming a device the manifest lacks (e.g. revoked): BadRecord",
      isinstance(res, str) and "not a device of the manifest" in res)

# resume keys never repeat the original keys
rs = prims.derive(D.L_RESUME, bytes([9]) * 32, 32)
k1 = D.resume_keys(rs, bytes(16), bytes(16))[0]
k2 = D.resume_keys(rs, bytes(16), bytes([1]) * 16)[0]
check("resume keys differ with nonce_E'", k1 != k2)

# §2.7 (0379f98): node_again, E's LAN node id after a restart
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: E402
from cryptography.hazmat.primitives import serialization  # noqa: E402
_rfc = Ed25519PrivateKey.from_private_bytes(bytes.fromhex(
    "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")).public_key().public_bytes(
    serialization.Encoding.Raw, serialization.PublicFormat.Raw)
check("Ed25519 from a seed: RFC 8032 section 7.1 test 1",
      _rfc.hex() == "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
seed_a, node_a = D.resume_node(bytes([1]) * 32, rs)
seed_b, node_b = D.resume_node(bytes([2]) * 32, rs)
check("node_again depends on E's DIK seed, so N's resume_secret alone doesn't make it",
      node_a != node_b and seed_a != prims.derive(D.L_RESUME_NODE, rs, 32) and len(node_a) == 32)
import devlink_sm as SM  # noqa: E402
_keep = SM.resume_node
SM.resume_node = lambda dik, r: (bytes(32), bytes(32))
try:
    e0, code0 = DV.link_code_and_parties(9001)
    n0 = SM.N(9002, code0, DV.T0)
    net0 = DV.Net("zero_node_again", e0, n0)
    DV.handshake(net0, e0, n0)
    net0.send("E", e0.type_digits(n0.shown_sas, net0.now))
    net0.run()
finally:
    SM.resume_node = _keep
check("an AccountHello whose node_again is zero aborts with BadRecord",
      any("node_again zero" in what + d or "BadRecord" in what + d for _, what, d in n0.events))

print("FAILURES:", fails)
raise SystemExit(1 if fails else 0)
