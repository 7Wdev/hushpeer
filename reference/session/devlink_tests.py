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
for mt, body, name in ((D.HELLO, b"\x02" + bytes(100), "a Hello of the wrong size"),
                       (D.CONFIRM, b"\x01" + bytes(32), "ver 0x01 (retired; DEVLINK_VERSION is 0x02)"),
                       (D.CONFIRM, b"\x03" + bytes(32), "an unknown ver"),
                       (0x09, b"\x02", "an unknown msg_type"),
                       (D.ABORT, b"\x02\x0d", "an Abort reason 13")):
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
check("records carry ver 0x02", D.record(1, b"x")[1] == 0x02)
check("the sealed AD starts with 0x02", D.ad(D.DIR_EN, 0, bytes(32))[0] == 0x02)
check("LinkCode stays ver 0x01", good[0] == 0x01)

# SyncLww undoes (§7.3 row 18): 24 B after tombstone_until_ms
X, DEV = bytes([0x58]) * 32, bytes([0xE0]) * 16
blk = D.encode_sync_lww(5, X, 5, DEV, 0)
unb = D.encode_sync_lww(6, X, 6, DEV, 0, (5, DEV))
check("a SyncLww body with a 32 B key is 90 B", len(blk) == 90 and len(unb) == 90)
check("a SyncLww body with a 1 B key is 59 B", len(D.encode_sync_lww(13, b"\x01", 1, DEV, 0)) == 59)
check("a Block row parses, undoes zero", D.parse_sync_lww(blk) == (5, X, 5, DEV, 0, None))
check("an Unblock row parses and names its Block", D.parse_sync_lww(unb) == (6, X, 6, DEV, 0, (5, DEV)))
check("undoes is the last 24 B", unb[-24:] == D.u64(5) + DEV and blk[-24:] == bytes(24))


def lww_rejects(body, why):
    try:
        D.parse_sync_lww(body)
        check(f"SyncLww {why} is refused", False)
    except D.Abort as a:
        check(f"SyncLww {why} is refused with BadRecord", a.reason == D.BAD_RECORD)


lww_rejects(unb[:-24] + bytes(24), "zero undoes on kind 6")
lww_rejects(blk[:-24] + D.u64(5) + DEV, "non-zero undoes on kind 5")
lww_rejects(D.encode_sync_lww(1, X, 5, DEV, 0)[:-1] + b"\x01", "one non-zero undoes byte on kind 1")
lww_rejects(unb[:-24] + D.u64(0) + DEV, "kind 6 undoes counter 0")
lww_rejects(unb[:-24] + D.u64(D.SYNC_COUNTER_MAX) + DEV, "kind 6 undoes counter SYNC_COUNTER_MAX")
lww_rejects(unb[:-24] + D.u64(2 ** 64 - 1) + DEV, "kind 6 undoes counter u64 max")
lww_rejects(unb[:-24] + D.u64(5) + bytes(16), "kind 6 undoes zero device")
check("kind 6 undoes counter SYNC_COUNTER_MAX - 1 is accepted",
      D.parse_sync_lww(unb[:-24] + D.u64(D.SYNC_COUNTER_MAX - 1) + DEV)[5] == (D.SYNC_COUNTER_MAX - 1, DEV))
lww_rejects(blk[:-24], "without undoes (the old 66 B layout)")
lww_rejects(blk + b"\x00", "with a trailing byte")
lww_rejects(D.encode_sync_lww(5, X, 0, DEV, 0), "counter 0")
lww_rejects(D.encode_sync_lww(5, X, D.SYNC_COUNTER_MAX, DEV, 0), "counter SYNC_COUNTER_MAX")
lww_rejects(D.encode_sync_lww(5, X, 5, bytes(16), 0), "zero device_id")
lww_rejects(D.encode_sync_lww(5, bytes(33), 5, DEV, 0), "key_len 33")
lww_rejects(b"\x05\x00" + bytes(56), "key_len 0")
lww_rejects(D.encode_sync_lww(21, X, 5, DEV, 0), "kind 21")
try:
    D.check_record_body(D.record(18, unb[:-24] + bytes(24)))
    check("N's state check refuses a bad SyncLww record", False)
except D.Abort as a:
    check("N's state check refuses a bad SyncLww record with BadRecord", a.reason == D.BAD_RECORD)

# resume keys never repeat the original keys
rs = prims.derive(D.L_RESUME, bytes([9]) * 32, 32)
k1 = D.resume_keys(rs, bytes(16), bytes(16))[0]
k2 = D.resume_keys(rs, bytes(16), bytes([1]) * 16)[0]
check("resume keys differ with nonce_E'", k1 != k2)

print("FAILURES:", fails)
raise SystemExit(1 if fails else 0)
