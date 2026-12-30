"""Vectors for the M5a account beacon and manifest object, the reintroduction, and backup version 2
(docs of 299e2a1, M5a §6.1-§6.3, §7.3, §7.4; orch's rulings on Q-BR-1 to Q-BR-19, 2026-12-28).

Three parts, each with an inputs file (committable, every input written out) and a results file
kept back until the Rust side has its own:

    python m5a_backup_vectors.py [inputs_dir [results_dir]]
        defaults: ../vectors/ and ../transcripts/m5a-backup/

    m5a-beacon-inputs.kat   m5a-reintro-inputs.kat   m5a-backupv2-inputs.kat
    results: the same names with -results.kat and .txt (`<case> <name>=<value>` lines, LF)

The inputs are made from TEST_DRBG patterns, but are written out, so how they were made doesn't matter.
"""

import hashlib
import os
import sys

if "--heard-ahead" in sys.argv:              # section 11 may then hold kind 28 too (none here)
    sys.argv.remove("--heard-ahead")
    os.environ["HP_HEARD_AHEAD"] = "1"

import cover_vectors as cv
import m5a_crypto as mc
import prims
from prims import u8, u16, u32, u64

# labels (M5a §7.6; M0 §5.2; M4 decision 2 and §15.8)
IDENTITY_BEACON = "hushpeer/v1/identity/beacon"
IDENTITY_BEACON_BLIND = "hushpeer/v1/identity/beacon-blind"
IDENTITY_BEACON_SEAL = "hushpeer/v1/identity/beacon-seal"
IDENTITY_MANIFEST_OBJECT = "hushpeer/v1/identity/manifest-object"
IDENTITY_REINTRO_LINK = "hushpeer/v1/identity/reintro-link"
REINTRODUCE = "hushpeer/v1/identity/reintroduce"
REINTRO_SECRET = "hushpeer/v1/identity/reintro-secret"
IDENTITY_BACKUP_PIECE = "hushpeer/v1/identity/backup-piece"
ACCOUNT_BACKUP = "hushpeer/v1/identity/backup-key"
NET_RECOVERY_BACKUP = b"hushpeer/v1/net/recovery-backup"     # Q-BR-14: its ASCII bytes in the AD
ROUTE_LINK_BINDING = "hushpeer/v1/route/link-binding"

PRESENCE_EPOCH = 21600
BEACON_VALUE_LEN = 512
BACKUP_PIECE_MAX = 7200
BACKUP_PIECE_DATA_MAX = 7197
BACKUP_PIECES_MAX = 73
MANIFEST_OBJECT_MAX = 96 * 1024
MANIFEST_OBJECT_PIECES_MAX = 14
BACKUP_V2_STEP = 16 * 1024
BACKUP_V2_MAX = 512 * 1024
REINTRO_NOTICE_PLAIN_LEN = 224
REINTRO_NOTICE_LEN = 266
SETUP_CONTACT_LEN = 7176
PREKEY_RECORD_LEN = 6860
AKS_LEN = 318                                                 # Q-BR-18 (orch's layout, 2026-12-28)
BACKUP_V2_VERSION = 0x03          # M5c-layouts §6 and §7: the blob's first byte and the AD's version byte


def pattern(name, n):
    return prims.derive("hushpeer/v1/test/drbg", b"m5a-backup-vectors|" + name.encode(), n)


def hx(b):
    return b.hex()


# --- shared encodings -------------------------------------------------------------------------

def anchors_bytes(anchors):
    """M0 §6.7 anchor entries: addr (16) ‖ port (2) ‖ relay node_key (32); Q-BR-5."""
    out = b""
    for addr, port, key in anchors:
        assert len(addr) == 16 and 1 <= port <= 0xFFFF and len(key) == 32
        out += addr + u16(port) + key
    return out


def object_ref(key, h, count):
    assert len(key) == 32 and any(key) and len(h) == 32 and 1 <= count <= MANIFEST_OBJECT_PIECES_MAX
    return key + h + u8(count)


def cut_pieces(sealed, max_pieces):
    """BackupPiece (§7.4): ver 0x02 ‖ index ‖ count ‖ data; every piece but the last full."""
    n = -(-len(sealed) // BACKUP_PIECE_DATA_MAX)
    assert 1 <= n <= max_pieces
    out = []
    for i in range(n):
        p = u8(2) + u8(i) + u8(n) + sealed[BACKUP_PIECE_DATA_MAX * i:BACKUP_PIECE_DATA_MAX * (i + 1)]
        assert len(p) <= BACKUP_PIECE_MAX
        out.append(p)
    return out


def aks(a):
    """Q-BR-18, orch's layout: suite 0x02 ‖ fmt 0x03 ‖ aks_version ‖ manifest_version ‖ effective_epoch
    ‖ tag_key ‖ addr_key ‖ intro_permitted ‖ intro_key ‖ mbox_count ‖ 5 × mbox_key ‖ beacon_pub ‖ 0x0000."""
    mk = a["mbox_keys"]
    assert len(mk) <= 5 and a["aks_version"] >= 1 and a["manifest_version"] >= 1
    intro = a["intro_key"] if a["intro_permitted"] else bytes(32)
    out = (u8(0x02) + u8(0x03) + u64(a["aks_version"]) + u64(a["manifest_version"]) + u64(a["effective_epoch"])
           + a["tag_key"] + a["addr_key"] + u8(1 if a["intro_permitted"] else 0) + intro + u8(len(mk))
           + b"".join(mk) + bytes(32 * (5 - len(mk))) + a["beacon_pub"] + bytes(2))
    assert len(out) == AKS_LEN and out[284:316] == a["beacon_pub"]
    return out


def aks_inputs(prefix, name, beacon_pub, mbox):
    permitted = mbox % 2 == 1
    a = {"aks_version": 7 + mbox, "manifest_version": 3, "effective_epoch": 20450 + mbox,
         "tag_key": pattern(name + "/tag_key", 32), "addr_key": pattern(name + "/addr_key", 32),
         "intro_permitted": permitted, "intro_key": pattern(name + "/intro_key", 32) if permitted else bytes(32),
         "mbox_keys": [pattern(f"{name}/mbox_key_{i}", 32) for i in range(mbox)], "beacon_pub": beacon_pub}
    kv = [(f"{prefix}aks_version", a["aks_version"]), (f"{prefix}manifest_version", a["manifest_version"]),
          (f"{prefix}effective_epoch", a["effective_epoch"]), (f"{prefix}tag_key", hx(a["tag_key"])),
          (f"{prefix}addr_key", hx(a["addr_key"])), (f"{prefix}intro_permitted", int(a["intro_permitted"])),
          (f"{prefix}intro_key", hx(a["intro_key"])),
          (f"{prefix}mbox_keys", ",".join(hx(k) for k in a["mbox_keys"]) or "-"),
          (f"{prefix}beacon_pub", hx(beacon_pub))]
    return a, kv


# --- part 1: the account beacon and the manifest object (§6.3 step 2, §7.4) -------------------

def beacon_case(name, beacon_seed, addr_key, unix_s, manifest_version, oref, anchors, nonce, seq, comment):
    bk_seed = prims.derive(IDENTITY_BEACON, beacon_seed, 32)
    bk_pub = mc.public_key(bk_seed)
    epoch = unix_s // PRESENCE_EPOCH
    h_raw = prims.derive(IDENTITY_BEACON_BLIND, addr_key + bk_pub + u64(epoch), 32)
    h, s_h = mc.clamp_h(h_raw)
    lookup = mc.blind_public(bk_pub, s_h)
    a2, rh2 = mc.blind_secret(bk_seed, s_h)
    assert mc.encode(mc.mul(a2, mc.G)) == lookup
    seal_key = prims.derive(IDENTITY_BEACON_SEAL, addr_key + u64(epoch), 32)
    ad = u8(0x02) + u8(0x10) + u64(epoch)
    assert manifest_version >= 1 and len(anchors) <= 3
    plain = (u8(0x01) + u64(manifest_version) + oref + u8(len(anchors)) + anchors_bytes(anchors)).ljust(BEACON_VALUE_LEN, b"\0")
    value = nonce + mc.xchacha_seal(seal_key, nonce, ad, plain)
    assert len(value) == 552
    signable = b"3:seqi" + str(seq).encode() + b"e1:v" + str(len(value)).encode() + b":" + value
    sig = mc.sign_expanded(a2, rh2, lookup, signable)
    inputs = [("case", "text:" + name), ("op", "text:beacon"), ("beacon_seed", hx(beacon_seed)),
              ("addr_key", hx(addr_key)), ("unix_s", unix_s), ("manifest_version", manifest_version),
              ("object_ref", hx(oref))]
    inputs += [(f"anchor_{i}", f"{hx(a)} {p} {hx(k)}") for i, (a, p, k) in enumerate(anchors)]
    inputs += [("nonce", hx(nonce)), ("seq", seq)]
    results = [("case", "text:" + name), ("bk_seed", hx(bk_seed)), ("bk_pub", hx(bk_pub)), ("epoch", epoch),
               ("h_raw", hx(h_raw)), ("h", hx(h)), ("lookup_key", hx(lookup)),
               ("target", hx(hashlib.sha1(lookup).digest())), ("signing_scalar", hx(a2.to_bytes(32, "little"))),
               ("signing_prefix", hx(rh2)), ("seal_key", hx(seal_key)), ("plain", hx(plain)), ("value", hx(value)),
               ("signature", hx(sig))]
    return (comment, inputs), (comment, results)


def manifest_object_case(name, account_id, manifest, records, object_key, nonce, comment):
    plain = u8(0x01) + u32(len(manifest)) + manifest + u8(len(records)) + b"".join(u32(len(r)) + r for r in records)
    sealed = nonce + mc.xchacha_seal(object_key, nonce, u8(0x02) + u8(0x11) + account_id, plain)
    assert len(sealed) <= MANIFEST_OBJECT_MAX
    h = prims.blake3(sealed)
    pieces = cut_pieces(sealed, MANIFEST_OBJECT_PIECES_MAX)
    tag_key = prims.derive(IDENTITY_MANIFEST_OBJECT, object_key, 32)
    tags = [prims.keyed_hash(tag_key, u8(i), 8) for i in range(len(pieces))]
    oref = object_ref(object_key, h, len(pieces))
    inputs = [("case", "text:" + name), ("op", "text:manifest_object"), ("account_id", hx(account_id)),
              ("manifest", hx(manifest))]
    inputs += [(f"record_{i}", hx(r)) for i, r in enumerate(records)]
    inputs += [("object_key", hx(object_key)), ("nonce", hx(nonce))]
    results = [("case", "text:" + name), ("plain_len", len(plain)), ("sealed_len", len(sealed)), ("object_hash", hx(h)),
               ("piece_count", len(pieces)), ("object_ref", hx(oref))]
    results += [(f"piece_{i}", hx(p)) for i, p in enumerate(pieces)]
    results += [(f"object_tag_{i}", hx(t)) for i, t in enumerate(tags)]
    return (comment, inputs), (comment, results), oref


def part_beacon():
    ins, res = [], []
    acc = pattern("account_id", 32)
    # manifest objects: one device (2 pieces), three devices (4 pieces), eight devices (13 pieces)
    orefs = []
    for name, n, mlen, comment in (("object_one_device", 1, 2_410, "one device: the object crosses one piece boundary"),
                                   ("object_three_devices", 3, 5_002, "three devices: four pieces"),
                                   ("object_eight_devices", 8, 31_705, "eight devices and the longest manifest (31 705 B, M0): thirteen pieces")):
        manifest = pattern(name + "/manifest", mlen)
        records = [pattern(f"{name}/record_{i}", PREKEY_RECORD_LEN) for i in range(n)]
        i_, r_, oref = manifest_object_case(name, acc, manifest, records, pattern(name + "/object_key", 32),
                                            pattern(name + "/nonce", 24), comment)
        ins.append(i_)
        res.append(r_)
        orefs.append(oref)
    seed = pattern("beacon_seed", 32)
    addr = pattern("addr_key", 32)
    anchors3 = [(bytes(10) + b"\xff\xff" + bytes([192, 0, 2, 10 + i]), 40000 + i, pattern(f"anchor_key_{i}", 32)) for i in range(3)]
    t = 1766880000                                     # 2025-12-28 00:00:00 UTC
    for name, ts, mv, oref, anc, seq, comment in (
            ("beacon_no_anchor", t, 5, orefs[0], [], 1766880000, "no anchor"),
            ("beacon_three_anchors", t, 5, orefs[1], anchors3, 1766880001, "three anchors, the same epoch"),
            ("beacon_next_epoch", t + PRESENCE_EPOCH, 6, orefs[2], anchors3[:1], 1766901600, "the next epoch: another lookup key and seal key")):
        i_, r_ = beacon_case(name, seed, addr, ts, mv, oref, anc, pattern(name + "/nonce", 24), seq, comment)
        ins.append(i_)
        res.append(r_)
    return ins, res


# --- part 2: the reintroduction (§6.3 step 6, §7.4) -------------------------------------------

def handshake_case(name, reintro_secret, link_secret, nonce_r, nonce_c, oref, setup, comment):
    k_pair = prims.derive(IDENTITY_REINTRO_LINK, reintro_secret, 32)
    lb = prims.derive(ROUTE_LINK_BINDING, link_secret + u8(0x02), 32)[:16]
    probe = prims.keyed_hash(k_pair, u8(0x01) + lb + nonce_r, 16)
    mac_c = prims.keyed_hash(k_pair, u8(0x02) + lb + nonce_r + nonce_c, 32)
    mac_r = prims.keyed_hash(k_pair, u8(0x03) + lb + nonce_r + nonce_c + oref, 32)
    mac_a = prims.keyed_hash(k_pair, u8(0x04) + lb + nonce_r + nonce_c + prims.blake3(setup), 32)
    assert len(setup) in (0, SETUP_CONTACT_LEN)
    hello = u8(1) + nonce_r + probe
    proof = u8(1) + nonce_c + mac_c
    offer = u8(1) + mac_r + oref
    answer = u8(1) + mac_a + u32(len(setup)) + setup
    assert (len(hello), len(proof), len(offer)) == (33, 49, 98) and len(answer) in (37, 7213)
    inputs = [("case", "text:" + name), ("op", "text:handshake"), ("reintro_secret", hx(reintro_secret)),
              ("link_secret", hx(link_secret)), ("nonce_r", hx(nonce_r)), ("nonce_c", hx(nonce_c)),
              ("object_ref", hx(oref)), ("setup", hx(setup) or "-")]
    results = [("case", "text:" + name), ("k_pair", hx(k_pair)), ("lb", hx(lb)), ("probe", hx(probe)),
               ("mac_c", hx(mac_c)), ("mac_r", hx(mac_r)), ("mac_a", hx(mac_a)), ("hello", hx(hello)),
               ("proof", hx(proof)), ("offer", hx(offer)), ("answer", hx(answer))]
    return (comment, inputs), (comment, results)


def notice_case(name, reintro_secret, sender, recipient, manifest_version, oref, anchors, nonce, comment):
    key = prims.derive(REINTRODUCE, reintro_secret, 32)
    ad = u8(0x02) + u8(0x02) + sender + recipient
    assert manifest_version >= 1 and len(anchors) <= 3
    plain = (u64(manifest_version) + oref + u8(len(anchors)) + anchors_bytes(anchors)).ljust(REINTRO_NOTICE_PLAIN_LEN, b"\0")
    assert len(plain) == REINTRO_NOTICE_PLAIN_LEN
    notice = u8(0x02) + u8(0x02) + nonce + mc.xchacha_seal(key, nonce, ad, plain)
    assert len(notice) == REINTRO_NOTICE_LEN
    oid, _, frags = cv.fragments(0x16, notice)      # Q-BR-11: one fragment 0 of type 0x16 (M1b §6.4)
    assert len(frags) == 1
    inputs = [("case", "text:" + name), ("op", "text:notice"), ("reintro_secret", hx(reintro_secret)),
              ("sender", hx(sender)), ("recipient", hx(recipient)), ("manifest_version", manifest_version),
              ("object_ref", hx(oref))]
    inputs += [(f"anchor_{i}", f"{hx(a)} {p} {hx(k)}") for i, (a, p, k) in enumerate(anchors)]
    inputs += [("nonce", hx(nonce))]
    results = [("case", "text:" + name), ("key", hx(key)), ("plain", hx(plain)), ("notice", hx(notice)),
               ("object_id", hx(oid)), ("fragment", hx(frags[0]))]
    return (comment, inputs), (comment, results)


def part_reintro():
    ins, res = [], []
    S, TH = pattern("setup_S", 128), pattern("setup_TH", 32)
    secret = prims.derive(REINTRO_SECRET, S + TH, 32)
    ins.append(("reintro_secret from a request's setup", [("case", "text:reintro_secret"), ("op", "text:reintro_secret"),
                                                          ("S", hx(S)), ("TH", hx(TH))]))
    res.append(("reintro_secret from a request's setup", [("case", "text:reintro_secret"), ("reintro_secret", hx(secret))]))
    oref = object_ref(pattern("object_key", 32), pattern("object_hash", 32), 2)
    link = pattern("link_secret", 32)
    for name, setup, comment in (("handshake_with_setup", pattern("setup", SETUP_CONTACT_LEN), "a setup in the answer"),
                                 ("handshake_has_session", b"", "setup_len = 0: C has a session already")):
        i_, r_ = handshake_case(name, secret, link, pattern(name + "/nonce_r", 16), pattern(name + "/nonce_c", 16),
                                oref, setup, comment)
        ins.append(i_)
        res.append(r_)
    sender, recipient = pattern("sender", 32), pattern("recipient", 32)
    anchors = [(bytes(10) + b"\xff\xff" + bytes([198, 51, 100, 7 + i]), 41000 + i, pattern(f"notice_anchor_{i}", 32)) for i in range(3)]
    for name, anc, comment in (("notice_three_anchors", anchors, "three anchors"),
                               ("notice_no_anchor", [], "no anchor: the same size")):
        i_, r_ = notice_case(name, secret, sender, recipient, 9, oref, anc, pattern(name + "/nonce", 24), comment)
        ins.append(i_)
        res.append(r_)
    return ins, res


# --- part 3: the recovery backup, version 2 (§6.1, §6.2, §7.4) --------------------------------

def week_of(unix_s):
    """Q-BR-15: weeks from Monday 1969-12-29; the week of 1970-01-01 is week 0."""
    return (unix_s // 86400 + 3) // 7


def name_field(b, n=64):
    assert len(b) <= n
    return u8(len(b)) + b.ljust(n, b"\0")


def encode_blob(d):
    sec = []
    sec.append(u8(1) + u16(1) + aks(d["own"]) + d["beacon_seed"])
    cs = b""
    for c in d["contacts"]:
        flags = (1 if c["verified"] else 0) | (2 if c["reintro_secret"] else 0) | (4 if c["not_answered"] else 0)
        assert 1 <= len(c["devices"]) <= 8 and len(set(c["devices"])) == len(c["devices"])
        cs += (c["account_id"] + u8(len(c["name"])) + c["name"] + u8(len(c["nickname"])) + c["nickname"] + u8(flags)
               + aks(c["aks"]) + u8(len(c["devices"])) + b"".join(c["devices"]) + (c["reintro_secret"] or b""))
    sec.append(u8(2) + u16(len(d["contacts"])) + cs)
    # M5c-layouts §6: one entry for each Block that stands, 98 B, strictly ascending by account ‖ counter ‖ device_id
    blocks = sorted(d["blocks"], key=lambda b: (b["account"], b["counter"], b["device_id"]))
    ents = [u64(b["counter"]) + b["device_id"] + b["account"] + u64(b["blocked_ms"]) + u8(b["source"]) + u8(b["again"])
            + b["S"] for b in blocks]
    assert all(len(e) == 98 for e in ents) and len(set(ents)) == len(ents)
    sec.append(u8(3) + u16(len(ents)) + b"".join(ents))
    sec.append(u8(4) + u16(len(d["mailboxes"])) + b"".join(
        u8(m["slot"]) + m["account_id"] + m["key"] + u8(m["state"]) + u64(m["asked_ms"]) + u64(m["listen_until_epoch"])
        for m in d["mailboxes"]))
    sec.append(u8(5) + u16(len(d["invites"])) + b"".join(
        i["invite_tag"] + u8(2) + i["seed"] + u8(1 if i["access_key"] else 0) + (i["access_key"] or bytes(32))
        + i["key_secret"] + name_field(i["label"]) + u64(i["created_ms"]) + u32(i["expiry_min"]) + u8(i["state"]) + u8(i["min_work"])
        + i["creator_device_id"] for i in d["invites"]))
    sec.append(u8(6) + u16(len(d["invite_prekeys"])) + b"".join(
        p["invite_tag"] + u32(p["prekey_id"]) + u64(p["created_s"]) + p["seed"] + u64(p["superseded_ms"])
        + u64(p["delete_after_ms"]) for p in d["invite_prekeys"]))
    sec.append(u8(7) + u16(len(d["settings"])) + b"".join(u8(i) + v for i, v in d["settings"]))
    sec.append(u8(8) + u16(1) + u64(d["manifest_floor"]))
    sec.append(u8(9) + u16(1) + u32(d["left_out"]))
    # M5c-layouts §6: section 11, last, after "left out": len (2) ‖ op, strictly ascending by kind and key
    ops = sorted(d["ops"], key=lambda o: (o[0], o[1]))
    assert len({(k, key) for k, key, _ in ops}) == len(ops)
    sec.append(u8(11) + u16(len(ops)) + b"".join(u16(len(op)) + op for _, _, op in ops))
    body = b"".join(sec)
    head = u8(BACKUP_V2_VERSION) + u64(d["seq"]) + d["seq_device"] + u32(d["made_week"]) + u32(len(body))
    assert len(head) == 33
    total = -(-(33 + len(body)) // BACKUP_V2_STEP) * BACKUP_V2_STEP
    assert total <= BACKUP_V2_MAX
    return (head + body).ljust(total, b"\0"), len(body)


def blob_inputs(d):
    kv = [("account_id", hx(d["account_id"])), ("seq", d["seq"]), ("seq_device", hx(d["seq_device"])),
          ("made_week", d["made_week"])]
    kv += d["own_kv"] + [("own.beacon_seed", hx(d["beacon_seed"]))]
    for n, c in enumerate(d["contacts"]):
        p = f"contact_{n}."
        kv += [(p + "account_id", hx(c["account_id"])), (p + "name", hx(c["name"]) or "-"),
               (p + "nickname", hx(c["nickname"]) or "-"), (p + "verified", int(c["verified"]))]
        kv += c["aks_kv"]
        kv += [(p + "devices", ",".join(hx(x) for x in c["devices"])), (p + "reintro_secret", hx(c["reintro_secret"]) if c["reintro_secret"] else "-"),
               (p + "not_answered", int(c["not_answered"]))]
    for n, b in enumerate(d["blocks"]):
        kv.append((f"block_{n}", f"{b['counter']} {hx(b['device_id'])} {hx(b['account'])} {b['blocked_ms']} {b['source']} "
                                 f"{b['again']} {hx(b['S'])}"))
    for n, m in enumerate(d["mailboxes"]):
        kv.append((f"mailbox_{n}", f"{m['slot']} {hx(m['account_id'])} {hx(m['key'])} {m['state']} {m['asked_ms']} {m['listen_until_epoch']}"))
    for n, i in enumerate(d["invites"]):
        kv.append((f"invite_{n}", f"{hx(i['invite_tag'])} {hx(i['seed'])} {hx(i['access_key']) if i['access_key'] else '-'} "
                                  f"{hx(i['label']) or '-'} {i['created_ms']} {i['expiry_min']} {i['state']} {i['min_work']} {hx(i['creator_device_id'])} "
                                  f"{hx(i['key_secret'])}"))
    for n, p in enumerate(d["invite_prekeys"]):
        kv.append((f"invite_prekey_{n}", f"{hx(p['invite_tag'])} {p['prekey_id']} {p['created_s']} {hx(p['seed'])} {p['superseded_ms']} {p['delete_after_ms']}"))
    for n, (i, v) in enumerate(d["settings"]):
        kv.append((f"setting_{n}", f"{i} {hx(v)}"))
    kv += [("manifest_floor", d["manifest_floor"]), ("left_out", d["left_out"])]
    for n, (k, _, op) in enumerate(d["ops"]):
        kv.append((f"op_{n}", f"{k} {hx(op)}"))
    return kv


def m5c_ops(name, contacts, blocks, seq_device):
    """Section 11's ops (M5c-layouts §4 and §6), with their headers: a Came of two contacts and of
    each blocked account, a Mark of a blocked account's device, Open now, the door list and a
    BlockedBy. Every body passes layout_vectors.check (M5c-layouts §4's decoder)."""
    import sync_wire as W
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "blocking"))
    import layout_vectors as LV
    out, c = [], [100]

    def op(kind, body, key):
        assert LV.check(kind, body) is None, (kind, LV.check(kind, body))
        c[0] += 1
        out.append((kind, key, W.encode_op(kind, c[0], seq_device, body)))

    t0 = 1766000000000
    for n, ct in enumerate(contacts[:2]):
        if n == 0:                                    # by a given key: number ‖ 28 zero bytes
            way, by, tail = 1, u32(0x00000123) + bytes(28), bytes(6)
        else:                                         # by a friend: day, n, named
            way, by, tail = 4, contacts[2]["account_id"], u32(20450) + u8(3) + u8(1)
        body = ct["account_id"] + u64(t0 + n) + u8(way) + by + tail
        op(23, body, body[:41] + by[:15])
    for n, b in enumerate(blocks):
        num = u32(0x40000000 | (0x2ABC + n))          # by a public copy
        body = b["account"] + u64(b["blocked_ms"] - 3600000) + u8(2) + num + bytes(28) + bytes(6)
        op(23, body, body[:41] + num + bytes(11))
    b0 = blocks[0]
    dev = pattern(f"{name}/blocked_device", 16)
    mark = pattern(f"{name}/mark", 8)
    op(24, b0["account"] + dev + u8(1) + mark + bytes(8), b0["account"] + dev)
    op(27, bytes(32) + u64(t0 + 5000), bytes(32) + u64(t0 + 5000))
    marks = sorted(pattern(f"{name}/door_{i}", 8) for i in range(128))
    op(29, b"".join(m + u32(20450 + 730 - i % 90) for i, m in enumerate(marks)), bytes(1))
    who, s_ = pattern(f"{name}/blocked_by", 32), pattern(f"{name}/s", 32)
    s_id = prims.derive("hushpeer/v1/block/id", s_, 32)[:8]
    op(31, who + s_id + u32(20450) + u8(1) + s_, who + s_id + u8(1))
    return out


def make_blob(name, n_contacts, seq):
    bs = pattern(name + "/own_beacon_seed", 32)
    own, own_kv = aks_inputs("own.", name + "/own", mc.public_key(prims.derive(IDENTITY_BEACON, bs, 32)), 3)
    contacts = []
    for n in range(n_contacts):
        cn = f"{name}/contact_{n}"
        a, akv = aks_inputs(f"contact_{n}.aks.", cn, mc.public_key(pattern(cn + "/bk_seed", 32)), n % 6)
        contacts.append({"account_id": pattern(cn + "/account_id", 32),
                         "name": f"Contact {n}".encode() if n % 7 else "Zoë Ångström".encode(),
                         "nickname": b"" if n % 3 else f"nick {n}".encode(), "verified": n % 2 == 0,
                         "aks": a, "aks_kv": akv,
                         "devices": [pattern(f"{cn}/device_{k}", 16) for k in range(1 + n % 8)],
                         "reintro_secret": pattern(cn + "/reintro_secret", 32) if n % 5 else None,
                         "not_answered": n % 4 == 3})
    d = {"account_id": pattern(name + "/account_id", 32), "seq": seq, "seq_device": pattern(name + "/seq_device", 16),
         "made_week": 2922, "own": own, "own_kv": own_kv, "beacon_seed": bs, "contacts": contacts,
         # three accounts, the first blocked twice (two of V's devices): four Blocks that stand
         "blocks": [{"counter": 7 + 3 * j, "device_id": pattern(f"{name}/block_dev_{j % 2}", 16),
                     "account": pattern(f"{name}/blocked_{k}", 32), "blocked_ms": 1766000000000 + k + j,
                     "source": 1 + k % 3, "again": j % 2, "S": pattern(f"{name}/S_{k}", 32)}
                    for j, k in enumerate((0, 1, 2, 0))],
         "mailboxes": [{"slot": s, "account_id": pattern(f"{name}/mbox_acc_{s}", 32), "key": pattern(f"{name}/mbox_key_{s}", 32),
                        "state": 2 if s < 2 else 1, "asked_ms": 1765000000000 + s, "listen_until_epoch": 0} for s in (0, 1, 3)],
         "invites": [{"invite_tag": pattern(f"{name}/inv_tag_{k}", 8), "seed": pattern(f"{name}/inv_seed_{k}", 32),
                      "access_key": pattern(f"{name}/inv_access_{k}", 32) if k else None,
                      "label": b"club" if k else b"", "created_ms": 1764000000000 + k, "expiry_min": 0 if k else 1440,
                      "state": 1, "min_work": 20 + k, "creator_device_id": pattern(f"{name}/inv_dev_{k}", 16),
                      "key_secret": pattern(f"{name}/inv_key_secret_{k}", 32)} for k in range(2)],
         "invite_prekeys": [{"invite_tag": pattern(f"{name}/inv_tag_{k}", 8), "prekey_id": 1 + k, "created_s": 1764000000 + k,
                             "seed": pattern(f"{name}/inv_pk_seed_{k}", 32), "superseded_ms": 0, "delete_after_ms": 0} for k in range(2)],
         "settings": [(1, u8(1)), (2, u8(0)), (3, u32(86400)), (4, name_field("Mira".encode()))],
         "manifest_floor": 12, "left_out": 0}
    d["ops"] = m5c_ops(name, contacts, d["blocks"], d["seq_device"])
    return d


def backup_case(name, root_seed, d, nonce, weeks, comment):
    backup_key = prims.derive(ACCOUNT_BACKUP, root_seed, 32)
    piece_key = prims.derive(IDENTITY_BACKUP_PIECE, root_seed, 32)
    plain, body_len = encode_blob(d)
    sealed = nonce + prims.aead_seal(backup_key, nonce, NET_RECOVERY_BACKUP + u8(BACKUP_V2_VERSION) + d["account_id"], plain)
    assert len(sealed) == len(plain) + 28
    pieces = cut_pieces(sealed, BACKUP_PIECES_MAX)
    inputs = [("case", "text:" + name), ("op", "text:backup_v2"), ("root_seed", hx(root_seed))] + blob_inputs(d)
    inputs += [("nonce", hx(nonce)), ("weeks", ",".join(str(w) for w in weeks))]
    results = [("case", "text:" + name), ("backup_key", hx(backup_key)), ("piece_key", hx(piece_key)),
               ("body_len", body_len), ("plain_len", len(plain)), ("plain", hx(plain)), ("sealed", hx(sealed)),
               ("piece_count", len(pieces))]
    results += [(f"piece_{i}", hx(p)) for i, p in enumerate(pieces)]
    for w in weeks:
        results += [(f"piece_tag_{w}_{i}", hx(prims.keyed_hash(piece_key, u32(w) + u8(i), 8))) for i in range(len(pieces))]
    return (comment, inputs), (comment, results)


def part_backup():
    ins, res = [], []
    root = pattern("root_seed", 32)
    ins.append(("week_of at the turn of a week", [("case", "text:week_of"), ("op", "text:week_of"),
                                                   ("unix_s", "1765756799,1765756800,0,345599,345600")]))
    res.append(("week_of at the turn of a week", [("case", "text:week_of")] +
                [(f"week_{t}", week_of(t)) for t in (1765756799, 1765756800, 0, 345599, 345600)]))
    for name, n, seq, comment in (("backup_small", 6, 41, "six contacts: one step of 16 KiB, three pieces"),
                                  ("backup_two_steps", 40, 1766880000, "forty contacts: two steps, five pieces")):
        d = make_blob(name, n, seq)
        i_, r_ = backup_case(name, root, d, pattern(name + "/nonce", 12), [2922, 2923], comment)
        ins.append(i_)
        res.append(r_)
    return ins, res


# --- files -------------------------------------------------------------------------------------

HEADS = {
    "beacon": """# M5a §6.3 step 2 and §7.4: the account beacon and the manifest object (docs of 299e2a1; orch's rulings
# on Q-BR-1..19, 2026-12-28). Generated by reference/session/m5a_backup_vectors.py; the results are in
# a file of their own, made by each side apart. Integers decimal, bytes hex, "-" for empty.
#
# op = manifest_object: plain = 0x01 ‖ u32(len manifest) ‖ manifest ‖ u8(count) ‖ (u32(len record) ‖ record) × count;
#   sealed = nonce (24) ‖ XChaCha20-Poly1305(object_key, nonce, 0x02 ‖ 0x11 ‖ account_id, plain);
#   object_hash = BLAKE3(sealed); pieces as BackupPiece (0x02 ‖ index ‖ count ‖ 7 197 B of data, the last shorter);
#   object_tag(i) = keyed_hash(derive_key(identity/manifest-object, object_key), u8(i))[..8];
#   results plain_len, sealed_len, object_hash, piece_count, object_ref, piece_i, object_tag_i.
# op = beacon: BK seed = derive_key(identity/beacon, beacon_seed); epoch = unix_s / 21600;
#   h_raw = derive_key(identity/beacon-blind, addr_key ‖ BK_pub ‖ u64_be(epoch)), clamped as M0 §4.3;
#   lookup_key = s_h · BK_pub; target = SHA-1(lookup_key); signing_scalar = s_h · a mod L (32 B little-endian),
#   signing_prefix = SHA-512("Derive temporary signing key hash input" ‖ RH)[0..32];
#   seal_key = derive_key(identity/beacon-seal, addr_key ‖ u64_be(epoch)), AD = 0x02 ‖ 0x10 ‖ u64_be(epoch);
#   plain = 0x01 ‖ u64(manifest_version) ‖ object_ref ‖ u8(anchors) ‖ anchors (addr 16 ‖ port 2 ‖ key 32) ‖ zeros to 512;
#   value = nonce ‖ XChaCha20-Poly1305; signature = Ed25519 with the blinded key over 3:seqi<seq>e1:v552:<value>.
#   An anchor input is "addr port key".
""",
    "reintro": """# M5a §6.3 step 6 and §7.4: the reintroduction (docs of 299e2a1; orch's rulings on Q-BR-1..19, 2026-12-28).
# Generated by reference/session/m5a_backup_vectors.py; the results are in a file of their own.
# Integers decimal, bytes hex, "-" for empty.
#
# op = reintro_secret: derive_key(identity/reintro-secret, S (128) ‖ TH (32)).
# op = handshake: k_pair = derive_key(identity/reintro-link, reintro_secret);
#   lb = derive_key(route/link-binding, link_secret ‖ 0x02)[..16];
#   probe = keyed_hash(k_pair, 01 ‖ lb ‖ nonce_r)[..16]; mac_c = keyed_hash(k_pair, 02 ‖ lb ‖ nonce_r ‖ nonce_c);
#   mac_r = keyed_hash(k_pair, 03 ‖ lb ‖ nonce_r ‖ nonce_c ‖ object_ref);
#   mac_a = keyed_hash(k_pair, 04 ‖ lb ‖ nonce_r ‖ nonce_c ‖ BLAKE3(setup)), BLAKE3 of the empty string if no setup;
#   bodies without the part header: hello = 01 ‖ nonce_r ‖ probe; proof = 01 ‖ nonce_c ‖ mac_c;
#   offer = 01 ‖ mac_r ‖ object_ref; answer = 01 ‖ mac_a ‖ u32(len setup) ‖ setup.
# op = notice: key = derive_key(identity/reintroduce, reintro_secret); AD = 02 ‖ 02 ‖ sender ‖ recipient;
#   plain = u64(manifest_version) ‖ object_ref ‖ u8(anchors) ‖ anchors ‖ zeros to 224;
#   notice = 02 ‖ 02 ‖ nonce (24) ‖ XChaCha20-Poly1305 (266 B); fragment = its one fragment of type 0x16 (M1b §6.4).
""",
    "backupv2": """# M5a §6.1, §6.2 and §7.4: the recovery backup, version 2 (docs of 299e2a1; orch's rulings on Q-BR-1..19,
# 2026-12-28). Generated by reference/session/m5a_backup_vectors.py; the results are in a file of their own.
# Integers decimal, bytes hex, "-" for empty; lists comma-separated.
#
# op = week_of: (unix_s / 86400 + 3) / 7 (the week of 1970-01-01 is 0, weeks start on Monday).
# op = backup_v2: backup_key = derive_key(identity/backup-key, root_seed); piece_key = derive_key(identity/backup-piece, root_seed);
#   BACKUP_V2_VERSION 3 (M5c-layouts §6 and §7, a65adaa8):
#   the blob: 03 ‖ u64(seq) ‖ seq_device ‖ u32(made_week) ‖ u32(body_len) ‖ body ‖ zeros to the next multiple of 16 KiB,
#   body = sections 1..9 and 11, each u8(section) ‖ u16(count) ‖ entries:
#     1 own set: the address key set (318 B: 02 ‖ 03 ‖ u64 aks_version ‖ u64 manifest_version ‖ u64 effective_epoch ‖
#       tag_key ‖ addr_key ‖ u8 intro_permitted ‖ intro_key ‖ u8 mbox_count ‖ 5 × mbox_key ‖ beacon_pub ‖ 0000) ‖ beacon_seed;
#     2 contacts: account_id ‖ u8 len ‖ name ‖ u8 len ‖ nickname ‖ u8 flags (1 verified, 2 has reintro_secret, 4 not answered yet) ‖
#       set (318) ‖ u8 devices ‖ device_id × n ‖ reintro_secret if flag 2;
#     3 blocks, each Block that stands, strictly ascending by account ‖ counter ‖ device_id: u64 counter ‖ device_id ‖
#       account ‖ u64 blocked_ms ‖ u8 source ‖ u8 again ‖ S (98 B); 4 mailboxes: u8 slot ‖ account_id ‖ key ‖ u8 state ‖ u64 asked_ms ‖
#       u64 listen_until_epoch; 5 invites (kind 2): invite_tag ‖ 02 ‖ seed ‖ u8 has_access ‖ access_key or zeros ‖ key_secret ‖ u8 len ‖
#       label zero-padded to 64 ‖ u64 created_ms ‖ u32 expiry_min ‖ u8 state ‖ u8 min_work ‖ creator_device_id;
#     6 invite prekeys: invite_tag ‖ u32 prekey_id ‖ u64 created_s ‖ seed ‖ u64 superseded_ms ‖ u64 delete_after_ms;
#     7 settings: u8 id ‖ value (1: 1 B, 2: 1 B, 3: u32, 4: u8 len ‖ name zero-padded to 64); 8 u64 manifest_floor; 9 u32 left_out;
#     11 M5c's ops, with their sync headers (SYNC_VERSION 3): u16 len ‖ op, strictly ascending by kind, then key (M5c-layouts §4).
#   sealed = nonce (12) ‖ ChaCha20-Poly1305(backup_key, nonce, "hushpeer/v1/net/recovery-backup" ‖ 03 ‖ account_id, blob);
#   pieces as BackupPiece; piece_tag_<week>_<i> = keyed_hash(piece_key, u32_be(week) ‖ u8(i))[..8].
#   Inputs of a mailbox: "slot account_id key state asked_ms listen_until_epoch"; of an invite: "invite_tag seed access_key
#   label created_ms expiry_min state min_work creator_device_id"; of an invite prekey: "invite_tag prekey_id created_s seed
#   superseded_ms delete_after_ms"; of a block: "counter device_id account blocked_ms source again S"; of a setting: "id value";
#   of an op of section 11: "kind op" (the op whole, header included). An invite's last field is its key_secret;
#   a contact's not_answered is flag 4. BackupPiece keeps its own ver 0x02.
""",
}


def write(path, head, items):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(head)
        for comment, kv in items:
            f.write("\n")
            if comment:
                f.write(f"# {comment}\n")
            for k, v in kv:
                f.write(f"{k} = {v}\n")


def lines(results):
    out = []
    for _, kv in results:
        case = kv[0][1].removeprefix("text:")
        for k, v in kv[1:]:
            out.append(f"{case} {k}={str(v).removeprefix('text:')}")
    return "".join(l + "\n" for l in out)


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    idir = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors")
    rdir = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m5a-backup")
    for part, build in (("beacon", part_beacon), ("reintro", part_reintro), ("backupv2", part_backup)):
        ins, res = build()
        assert [kv[0] for _, kv in ins] == [kv[0] for _, kv in res]
        write(os.path.join(idir, f"m5a-{part}-inputs.kat"), HEADS[part], ins)
        write(os.path.join(rdir, f"m5a-{part}-results.kat"), f"# results of the Python reference for m5a-{part}-inputs.kat\n", res)
        txt = lines(res)
        with open(os.path.join(rdir, f"m5a-{part}-results.txt"), "w", encoding="utf-8", newline="\n") as f:
            f.write(txt)
        print(f"{part}: {len(ins)} cases, {txt.count(chr(10))} lines")


if __name__ == "__main__":
    main()
